import {
  ClientError,
  type EventSubscribeOutput,
  type ExperimentalJobListOutput,
  type FormInfo,
  type JsonValue,
  type LocationRef,
  type ModelRef,
  type YukiOshiClient,
  type PermissionRequest,
  type SessionMessageAssistantTool,
  type SessionMessageIdle,
  type SessionMessageInfo,
} from "@yukioshi/client/promise"
import { SessionMessage } from "@yukioshi/schema/session-message"
import { Goal } from "@yukioshi/schema/goal"
import { EOL } from "node:os"
import { toolOutputText, type MiniToolPart } from "@yukioshi/tui/mini/tool"
import { UI } from "./ui"
import { explainRunFailure } from "./error-advice"
import { executePostTurnVerification } from "./verification"
import { EXIT, checkAnswer, goalExitCode, schemaInstruction } from "./outcome"
import { formatFileChanges } from "@yukioshi/core/files-changed-summary"

type Stop = "turns" | "cost" | "timeout"

type Input = {
  client: YukiOshiClient
  sessionID: string
  location: LocationRef
  /** The prompt text, or with `command`, the command's arguments. */
  message: string
  /** `--command`: a slash command to run with `message` as its arguments, instead of a plain prompt. */
  command?: string
  files: { uri: string; name: string }[]
  agent?: string
  model?: ModelRef
  thinking: boolean
  format: "default" | "json"
  auto: boolean
  /** `--mode`: stored with the session before the prompt is sent. */
  mode?: "manual" | "auto" | "auto-all" | "plan" | "review"
  /** Stops the run at this many model turns of its own session (exit code 5). */
  maxTurns?: number
  /** Stops the run once its replies, subagents included, have cost this many dollars (exit code 6). */
  maxCost?: number
  /** The --max-cost of the whole batch when maxCost is only what is left of it for this prompt; the stop note names it. */
  maxCostOfRun?: number
  /** `--timeout`: stops the run this many milliseconds after it starts (exit code 7). Undefined means no limit. */
  timeoutMs?: number
  /** The final answer must match this JSON Schema; it is printed as JSON on stdout, and everything else goes to stderr. */
  outputSchema?: Record<string, unknown>
  /** The server is private to this run, so MCP input requests in its location are this run's too. */
  standalone: boolean
  /** Aborted on SIGINT or SIGTERM: the run cancels its Session and background jobs, then returns. */
  signal: AbortSignal
  renderTool: (part: SessionMessageAssistantTool) => Promise<void>
  renderToolError: (part: SessionMessageAssistantTool) => Promise<void>
  /** Reports a failed request; without it the run rejects with that error. */
  reportError?: (error: unknown) => void
  /** How long an undelivered inbox item may wait for its wake to start before the run stops waiting on it. */
  inboxGrace?: number
  /**
   * How long background shell commands may keep the run open after it has otherwise ended, in milliseconds (the
   * background_shell.run_wait_seconds setting). Undefined waits for them as long as they run; subagents always wait.
   */
  runWaitMs?: number
  /** `--verify`: check the files this turn changed, once the turn has settled. */
  verify?: boolean
  /** `--skip-verify`: report the checks as skipped. */
  skipVerify?: boolean
  /** Prints the files the run changed on stderr after it; `--no-summary` turns it off. */
  summary?: boolean
  /** Called once when the prompt's run has ended, with its exit code and what its replies cost (`--input-format`, `batch`). */
  onFinish?: (result: { exitCode: number; cost: number }) => void
}

// How often a run that waits with a deadline checks the deadline again while nothing else happens.
const RUN_WAIT_POLL_MS = 1000

type Event = EventSubscribeOutput
type Job = ExperimentalJobListOutput[number]
type RunError = { type: string; message: string }
type Outcome = Pick<SessionMessageIdle, "id" | "outcome" | "error">

type Tool = {
  id: string
  timestamp: number
  name: string
  input: Record<string, JsonValue>
  raw?: string
  call?: { executed: boolean; state: SessionMessageAssistantTool["native"] }
  metadata: Record<string, JsonValue>
}

const INBOX_GRACE_MS = 2_000

const QUESTION_CANCELLED_FEEDBACK =
  "This non-interactive run cannot ask the user questions, so the question was cancelled. Continue without an answer; make reasonable assumptions and state them."

const PERMISSION_REJECTED_FEEDBACK =
  "This non-interactive run cannot ask the user for permission, so the request was rejected. Continue without this action."

/**
 * Runs one prompt to completion:
 *
 *   admitting → running → settling → waiting for this prompt's jobs → done(exit code)
 *   any state + abort (SIGINT/SIGTERM) → cancelling → done
 */
export async function runNonInteractivePrompt(input: Input) {
  const started = Date.now()
  const controller = new AbortController()
  const stream = input.client.event.subscribe({ signal: controller.signal })[Symbol.asyncIterator]()
  if ((await stream.next()).done) throw new Error("Event stream disconnected before prompt admission")

  // A prompt gets its ID up front. A command makes its own prompt, so its ID is learned once the command has run.
  const promptID = input.command === undefined ? SessionMessage.ID.create() : undefined
  let messageID: string | undefined = promptID
  const render = renderer(input)
  const state = {
    phase: "running" as "running" | "settled" | "cancelling",
    promoted: false,
    // Every inbox item delivered in this Session, so that a delivery seen before the command returns still counts.
    delivered: new Set<string>(),
    admission: undefined as Promise<{ time: { created: number } }> | undefined,
    failure: undefined as RunError | undefined,
    outcomes: [] as Outcome[],
    // Sessions in this run's tree that own jobs; an execution ending in one can change background state.
    jobSessions: new Set([input.sessionID]),
    ended: deferred(),
    started: deferred(),
    // --max-turns and --max-cost: the reason the run was stopped, and what its replies have cost so far.
    stop: undefined as Stop | undefined,
    // The replies of the finished turns, by message, so that a turn seen live and in the saved session counts once.
    turns: new Set<string>(),
    costs: new Map<string, number>(),
  }
  // Aborted when a limit is reached; the run then cancels like it does on SIGINT.
  const halt = new AbortController()
  const stopRun = (reason: Stop) => {
    if (state.stop) return
    state.stop = reason
    halt.abort()
  }
  // --timeout counts from the start of this run and stops it the same way a limit does.
  const timer = input.timeoutMs === undefined ? undefined : setTimeout(() => stopRun("timeout"), input.timeoutMs)

  // Subagents' asks belong to this run too; other sessions on a shared server must be left alone.
  const owned = new Map([[input.sessionID, Promise.resolve(true)]])
  const ownsSession = (sessionID: string): Promise<boolean> => {
    const known = owned.get(sessionID)
    if (known) return known
    const result = input.client.session.get({ sessionID }).then(
      (session) => (session.parentID ? ownsSession(session.parentID) : false),
      () => false,
    )
    owned.set(sessionID, result)
    return result
  }

  const replyPermission = async (request: PermissionRequest) => {
    // A request for a private address is never approved unattended: --auto does not reach it.
    const approve = input.auto && request.metadata?.required !== true && request.metadata?.private_address === undefined
    // An unattended run says why a private address was refused and how to allow it.
    const why =
      request.message ??
      (request.metadata?.private_address === undefined
        ? undefined
        : (await import("@yukioshi/core/permission/private-address")).refusalText(request.action, request.resources))
    if (!approve)
      UI.println(
        UI.Style.TEXT_WARNING_BOLD + "!",
        UI.Style.TEXT_NORMAL +
          `permission requested: ${request.action} (${request.resources.join(", ")}); auto-rejecting` +
            (why ? `. ${why}` : ""),
      )
    await input.client.permission
      .reply({
        sessionID: request.sessionID,
        requestID: request.id,
        decision: approve ? "once" : "reject",
        ...(approve ? {} : { message: [PERMISSION_REJECTED_FEEDBACK, why].filter(Boolean).join(" ") }),
      })
      .catch(() => {})
  }

  // A cancelled question lets the model continue; any other input request fails the run.
  // MCP elicitations belong to the "global" sentinel rather than a session; on a shared server they
  // may belong to another client.
  const ownsForm = (form: Pick<FormInfo, "sessionID">, location: LocationRef | undefined) =>
    form.sessionID === "global"
      ? input.standalone && location?.directory === input.location.directory
      : ownsSession(form.sessionID)

  const cancelForm = async (form: Pick<FormInfo, "id" | "sessionID" | "title" | "metadata">) => {
    const question = form.metadata?.kind === "question"
    await input.client.session.form
      .cancel(
        { sessionID: form.sessionID, formID: form.id, ...(question ? { message: QUESTION_CANCELLED_FEEDBACK } : {}) },
        // A global form is found through its location.
        ...(form.sessionID === "global"
          ? [{ headers: { "x-yukioshi-directory": encodeURIComponent(input.location.directory) } }]
          : []),
      )
      .catch((error) => {
        if (!formAlreadySettled(error)) throw error
      })
    if (!question)
      state.failure ??= {
        type: "unknown",
        message: `Cancelled a request for input this run cannot answer: ${form.title}`,
      }
  }

  const consume = async () => {
    while (true) {
      const next = await stream.next().catch((error) => {
        if (controller.signal.aborted) return { done: true as const, value: undefined }
        throw error
      })
      if (next.done) {
        if (controller.signal.aborted) return
        throw new Error("Event stream disconnected during prompt execution")
      }
      const event = next.value
      if (event.type === "tui.toast.show") {
        if (["Settings", "Code search", "Hooks"].includes(event.data.title ?? "")) process.stderr.write(event.data.message + EOL)
        continue
      }
      if (event.type === "permission.asked") {
        if (await ownsSession(event.data.sessionID)) await replyPermission(event.data)
        continue
      }
      if (event.type === "form.created") {
        if (await ownsForm(event.data.form, event.location)) await cancelForm(event.data.form)
        continue
      }
      if (!("sessionID" in event.data)) continue
      const sessionID = event.data.sessionID
      if (
        (event.type === "session.step.started" ||
          event.type === "session.step.ended" ||
          event.type === "session.step.failed") &&
        // The result event of --format json counts turns, so they are counted without a limit too.
        (input.format === "json" || input.maxTurns !== undefined || input.maxCost !== undefined) &&
        (await ownsSession(sessionID))
      ) {
        // --max-turns counts this session's finished model turns; --max-cost adds up every reply in the run.
        if (event.type !== "session.step.started" && event.data.cost !== undefined) {
          state.costs.set(event.data.assistantMessageID, event.data.cost)
          const spent = total(state.costs)
          if (input.maxCost !== undefined && spent >= input.maxCost) stopRun("cost")
        }
        if (sessionID === input.sessionID) {
          if (event.type === "session.step.ended") {
            state.turns.add(event.data.assistantMessageID)
            // The model asked for tools, so another turn would follow: stop before it starts.
            if (input.maxTurns !== undefined && event.data.finish === "tool-calls" && state.turns.size >= input.maxTurns)
              stopRun("turns")
          }
          if (input.maxTurns !== undefined && event.type === "session.step.started" && state.turns.size >= input.maxTurns)
            stopRun("turns")
        }
      }
      // A step a spending limit refused ends the run with the budget exit code, as --max-cost does.
      if (event.type === "session.step.failed" && event.data.error.type === "budget" && sessionID === input.sessionID)
        state.failure ??= event.data.error
      // The 80% notice of a spending limit, once per limit, on stderr so that the answer on stdout stays clean.
      if (event.type === "session.budget.warned" && sessionID === input.sessionID)
        process.stderr.write(event.data.message + EOL)
      const terminal = terminalOutcome(event)
      if (state.jobSessions.has(sessionID)) {
        if (event.type === "session.execution.started") {
          if (state.phase === "cancelling") void input.client.session.interrupt({ sessionID }).catch(() => {})
          state.started.resolve()
          state.started = deferred()
        }
        if (terminal) {
          state.ended.resolve()
          state.ended = deferred()
        }
      }
      if (sessionID !== input.sessionID) continue
      if (event.type === "session.inbox.delivered") {
        state.delivered.add(event.data.inboxID)
        if (event.data.inboxID === messageID) state.promoted = true
      }
      // A busy period that ends before this prompt is delivered leaves the prompt queued for good.
      // "superseded" ends the turn a dead process left behind, which this prompt takes over: not this run's failure.
      const takeover = event.type === "session.execution.interrupted" && event.data.reason === "superseded"
      if (terminal && !takeover && !state.promoted && terminal.error) state.failure ??= terminal.error
      if (terminal && state.promoted) state.outcomes.push(terminal)
      if (state.promoted && state.phase === "running") await render.event(event)
    }
  }

  // The jobs this prompt started (older ones belong to someone else), or `[]` while one of their wakes
  // is queued or running. Work moves job → inbox → active, so reading in that order can't miss it.
  const background = async () => {
    // Any execution in the tree starting or ending from here on means queued work is moving.
    const moved = Promise.race([state.started.promise, state.ended.promise])
    const since = (await state.admission)?.time.created
    if (since === undefined) return undefined
    const jobs = await input.client.experimental.job
      .list({ sessionID: input.sessionID, descendants: true })
      .catch((error) => {
        // Servers older than the job list endpoint answer 404 with no JSON body; they have no jobs to report.
        if (error instanceof ClientError && error.reason === "UnsupportedContentType") return []
        throw error
      })
    // A persistent shell outlives the task on purpose; waiting on it would keep the run open forever.
    const running = jobs.filter(
      (job) => job.time.started >= since && !(job.kind === "shell" && job.persistent === true),
    )
    running.forEach((job) => {
      state.jobSessions.add(job.sessionID)
      if (job.kind === "subagent") state.jobSessions.add(job.childSessionID)
    })
    if (running.length > 0) return running
    const inboxes = await Promise.all(
      [...state.jobSessions].map((sessionID) => input.client.session.inbox.list({ sessionID })),
    )
    // Only tracked sessions wake this wait. An older child may itself be waiting for this run to exit.
    const active = await input.client.session.active()
    if (Object.keys(active).some((sessionID) => state.jobSessions.has(sessionID))) return running
    if (!inboxes.some((inbox) => inbox.length > 0)) return undefined
    // A woken inbox item starts its execution within moments. One admitted with `resume: false` after the
    // Session went idle waits for a wake this run never sends, so waiting on it would never end.
    return (await within(moved, input.inboxGrace ?? INBOX_GRACE_MS)) ? running : undefined
  }

  // Persistent shells outlive the turn by design; stop this run's remaining ones before the process exits.
  const stopPersistentShells = async () => {
    const since = (await state.admission?.catch(() => undefined))?.time.created
    if (since === undefined) return
    const jobs = await input.client.experimental.job
      .list({ sessionID: input.sessionID, descendants: true })
      .catch(() => [])
    await Promise.all(
      jobs
        .filter((job) => job.time.started >= since && job.kind === "shell" && job.persistent === true)
        .map((job) => input.client.experimental.job.cancel({ id: job.id, quiet: true }).catch(() => {})),
    )
  }

  // A command sends its own prompt, so the run finds it as the one new user item once the command has run.
  // A command that sends no prompt leaves messageID unset: the run then waits only for its background jobs.
  const admitCommand = async (name: string) => {
    const before = await promptIDs(input.client, input.sessionID)
    const created = Date.now()
    // An MCP prompt ("server:prompt") becomes a command once its server has connected, which a fresh run can outpace.
    const deadline = created + (name.includes(":") ? MCP_COMMAND_WAIT_MS : 0)
    while (true) {
      const failed = await input.client.session
        .command({ sessionID: input.sessionID, name, text: input.message, files: input.files, delivery: "steer" })
        .then(
          () => undefined,
          (error: unknown) => ({ error }),
        )
      if (!failed) break
      const missing = failed.error instanceof Error && failed.error.name === "CommandNotFoundError"
      if (!missing || Date.now() >= deadline) throw await commandError(input.client, failed.error, name)
      await new Promise((resolve) => setTimeout(resolve, 100))
    }
    messageID = await newPromptID(input.client, input.sessionID, before)
    if (messageID !== undefined && state.delivered.has(messageID)) state.promoted = true
    return { time: { created } }
  }

  const lifecycle = async () => {
    // admitting
    if (input.agent) await input.client.session.switchAgent({ sessionID: input.sessionID, agent: input.agent })
    if (input.model) await input.client.session.switchModel({ sessionID: input.sessionID, model: input.model })
    // Nothing is sent when the mode cannot be set: the run would be allowed more than was asked for.
    if (input.mode) await input.client.permission.mode.set({ sessionID: input.sessionID, mode: input.mode })
    // The server holds --max-turns and --max-cost too: this client can learn of a finished step after the next one has
    // begun. Sent before the prompt, and not sent at all when it cannot be set.
    if (input.maxTurns !== undefined || input.maxCost !== undefined) {
      const [session, last] = await Promise.all([
        input.client.session.get({ sessionID: input.sessionID }),
        input.client.message.list({ sessionID: input.sessionID, limit: 1, order: "desc" }),
      ])
      const after = last.data[0]?.id ?? ""
      // A limit of an earlier run is dropped, not carried into this one.
      const { turnLimit, costLimit, ...metadata } = session.metadata ?? {}
      await input.client.session.update({
        sessionID: input.sessionID,
        metadata: {
          ...metadata,
          ...(input.maxTurns !== undefined && { turnLimit: { limit: input.maxTurns, after } }),
          ...(input.maxCost !== undefined && { costLimit: { limit: input.maxCost, after } }),
        },
      })
    }
    if (input.signal.aborted) return
    // A failed stream rejects whatever wait is pending, since no further end could be seen.
    consume().catch((error) => state.ended.reject(error))
    state.admission =
      input.command === undefined
        ? input.client.session.prompt({
            sessionID: input.sessionID,
            id: promptID,
            text: input.outputSchema ? input.message + schemaInstruction(input.outputSchema) : input.message,
            files: input.files,
            delivery: "steer",
          })
        : admitCommand(input.command)
    await state.admission
    const [permissions, forms, globals] = await Promise.all([
      input.client.permission.list({ sessionID: input.sessionID }).catch(() => []),
      input.client.session.form.list({ sessionID: input.sessionID }).catch(() => []),
      input.standalone
        ? input.client.form.list({ location: { directory: input.location.directory } }).catch(() => undefined)
        : undefined,
    ])
    await Promise.all([
      ...permissions.map(replyPermission),
      ...forms.map(cancelForm),
      ...(globals?.data.filter((form) => ownsForm(form, globals.location) === true) ?? []).map(cancelForm),
    ])

    // running → settling → waiting for this prompt's jobs
    let waited = false
    let shown = 0
    let waitedSince: number | undefined
    while (true) {
      const ended = state.ended.promise
      await input.client.experimental.session.wait({ sessionID: input.sessionID })
      if (input.signal.aborted) return
      const projected = await projectedMessages(input.client, input.sessionID, messageID)
      if (
        messageID === undefined ||
        state.failure ||
        state.outcomes.length > 0 ||
        projected.messages.some((item) => item.type === "idle")
      ) {
        const pending = state.failure ? undefined : await background()
        if (!pending) return { ...projected, noPrompt: messageID === undefined, background: waited }
        if (pending.length > 0 && pending.length !== shown) render.waiting(pending)
        shown = pending.length || shown
        waited = true
        if (input.runWaitMs !== undefined && pending.length > 0) {
          // Background shell commands get the run wait, then they are stopped; subagents in the list still wait.
          waitedSince ??= Date.now()
          if (Date.now() - waitedSince >= input.runWaitMs) {
            await Promise.all(
              pending
                .filter((job) => job.kind === "shell")
                .map((job) => input.client.experimental.job.cancel({ id: job.id, quiet: true }).catch(() => {})),
            )
            if (pending.every((job) => job.kind === "shell"))
              return { ...projected, noPrompt: messageID === undefined, background: waited }
          }
        }
      }
      await (input.runWaitMs === undefined
        ? ended
        : Promise.race([ended, new Promise<void>((resolve) => setTimeout(resolve, RUN_WAIT_POLL_MS))]))
    }
  }

  // cancelling: a wake can still start after the interrupt (the notice each cancelled job queues),
  // so the consumer interrupts every execution that starts until the tree is quiet.
  const cancel = async () => {
    state.phase = "cancelling"
    if (!(await state.admission?.catch(() => undefined))) return
    if (!state.promoted && messageID !== undefined)
      await input.client.session.inbox.cancel({ sessionID: input.sessionID, inboxID: messageID }).catch(() => {})
    const running = (await background().catch(() => undefined)) ?? []
    await Promise.all([
      input.client.session.interrupt({ sessionID: input.sessionID }).catch(() => {}),
      ...running.map((job) =>
        (job.kind === "shell"
          ? input.client.shell.remove({ id: job.shellID, location: { directory: input.location.directory } })
          : job.kind === "subagent"
            ? input.client.session.interrupt({ sessionID: job.childSessionID })
            : job.kind === "codemode"
              ? input.client.experimental.job.cancel({ id: job.id })
              : Promise.resolve()
        ).catch(() => {}),
      ),
    ])
    while (true) {
      const ended = state.ended.promise
      await input.client.experimental.session.wait({ sessionID: input.sessionID })
      const pending = await background()
      // Image and video jobs can't be cancelled through the API, so waiting on them would only hold the exit.
      if (!pending || (pending.length > 0 && pending.every((job) => job.kind === "image" || job.kind === "video")))
        return
      await ended
    }
  }

  try {
    const running = lifecycle()
    const aborted = new Promise<undefined>((resolve) => {
      input.signal.addEventListener("abort", () => resolve(undefined), { once: true })
      halt.signal.addEventListener("abort", () => resolve(undefined), { once: true })
    })
    const settled = await Promise.race([running, aborted])
    // A run that has already settled is not stopped by a timeout that fires while its output is printed.
    if (settled) clearTimeout(timer)
    // Requests failing during or after cancellation (e.g. the private server shutting down) are ignored.
    if (!settled) {
      running.catch(() => {})
      await cancel().catch(() => {})
      if (state.stop) stopped(state.stop, input, state.turns.size, state.costs)
      return
    }
    state.phase = "settled"
    // The session can go idle before the last live events arrive; the saved messages hold what they missed.
    for (const message of settled.messages) {
      if (message.type !== "assistant") continue
      if (message.cost !== undefined) state.costs.set(message.id, message.cost)
      // As live: a turn that ended counts whatever its finish reason, a turn that failed does not.
      if (message.finish !== undefined && !message.error) state.turns.add(message.id)
    }
    await render.reconcile(settled.messages)
    if (input.verify || input.skipVerify) {
      await executePostTurnVerification({
        cwd: input.location.directory,
        client: input.client,
        sessionID: input.sessionID,
        skip: input.skipVerify,
        json: input.format === "json",
        emit:
          input.format === "json"
            ? (type, data) =>
                process.stdout.write(JSON.stringify({ type, timestamp: Date.now(), sessionID: input.sessionID, ...data }) + EOL)
            : undefined,
      })
    }
    if (input.summary !== false) await printFileChanges(input.client, input.sessionID, input.location.directory, settled.messages)
    // A limit reached during the run decides the exit code, whatever the interruption that followed reported.
    if (state.stop) return stopped(state.stop, input, state.turns.size, state.costs)
    const error = settled.noPrompt ? state.failure : finalError(settled, state)
    if (error) {
      render.error({ ...error, message: explainRunFailure(error) })
      if (error.type === "budget") return finish(input, EXIT.maxCost, "budget", state.turns.size, state.costs)
      return finish(input, EXIT.error, "error", state.turns.size, state.costs)
    }
    const goal = await goalPaused(input, started)
    if (input.outputSchema) answerWithSchema(finalAnswer(settled.messages), input.outputSchema)
    const code = typeof process.exitCode === "number" ? process.exitCode : EXIT.ok
    finish(input, code, goal ?? (code ? "error" : "done"), state.turns.size, state.costs)
  } catch (error) {
    // A request that failed during the run still ends the output of --format json with a result event, after
    // the error it reports.
    input.reportError?.(error)
    finish(input, EXIT.error, "error", state.turns.size, state.costs)
    if (!input.reportError) throw error
  } finally {
    clearTimeout(timer)
    controller.abort()
    void stream.return?.(undefined).catch(() => {})
    await stopPersistentShells()
  }
}

/**
 * The files the run's turns changed, on stderr so that the answer on stdout stays clean. One diff from the first
 * prompt to the last covers every turn of the run, because a range runs through the turns between its ends.
 */
async function printFileChanges(
  client: YukiOshiClient,
  sessionID: string,
  directory: string,
  messages: SessionMessageInfo[],
) {
  const prompts = messages.filter((message) => message.type === "user")
  if (prompts.length === 0) return
  const diffs = await client.session
    .diff({ sessionID, from: prompts[0]!.id, to: prompts.at(-1)!.id, context: 0 })
    .catch(() => [])
  const summary = formatFileChanges(diffs, directory)
  if (summary) process.stderr.write(summary + EOL)
}

const total = (costs: ReadonlyMap<string, number>) => [...costs.values()].reduce((sum, cost) => sum + cost, 0)

/** Sets the exit code and, with --format json, the final "result" event that says why the run ended. */
function finish(
  input: Pick<Input, "format" | "sessionID" | "onFinish">,
  code: number,
  reason: string,
  turns: number,
  costs: ReadonlyMap<string, number>,
) {
  process.exitCode = code
  input.onFinish?.({ exitCode: code, cost: total(costs) })
  if (input.format === "json")
    process.stdout.write(
      JSON.stringify({
        type: "result",
        timestamp: Date.now(),
        sessionID: input.sessionID,
        exit_code: code,
        reason,
        turns,
        cost: total(costs),
      }) + EOL,
    )
}

/** Exit code and note for a run stopped at --max-turns, --max-cost or --timeout. */
function stopped(
  reason: Stop,
  input: Pick<Input, "maxTurns" | "maxCost" | "maxCostOfRun" | "timeoutMs" | "format" | "sessionID" | "onFinish">,
  turns: number,
  costs: ReadonlyMap<string, number>,
) {
  finish(input, stopExitCode(reason), reason === "timeout" ? "timeout" : `max_${reason}`, turns, costs)
  UI.println(UI.Style.TEXT_WARNING_BOLD + "!", UI.Style.TEXT_NORMAL + stopNote(reason, input))
}

/** The exit code of a run stopped by --max-turns (5), --max-cost (6) or --timeout (7). */
export function stopExitCode(reason: Stop) {
  return reason === "turns" ? EXIT.maxTurns : reason === "cost" ? EXIT.maxCost : EXIT.timeout
}

/** The one-line note on stderr that says which limit stopped the run and its value. */
export function stopNote(reason: Stop, limits: Pick<Input, "maxTurns" | "maxCost" | "maxCostOfRun" | "timeoutMs">) {
  if (reason === "turns") return `Stopped at --max-turns ${limits.maxTurns}.`
  if (reason === "cost") return `Stopped at --max-cost ${limits.maxCostOfRun ?? limits.maxCost} dollars.`
  return `Stopped at --timeout ${(limits.timeoutMs ?? 0) / 1000} seconds.`
}

/**
 * A goal that paused during this run ends it with its own exit code (3 when it needs the user, 4 when it used all
 * its rounds). `/goal resume` continues it.
 */
async function goalPaused(input: Pick<Input, "client" | "sessionID" | "location">, since: number) {
  // A goal that cannot be read leaves the run's own exit code alone.
  let goal: Goal.State | null | undefined
  try {
    goal = await input.client
      .rpc(Goal.Definition)
      .get({ sessionID: input.sessionID }, { location: { directory: input.location.directory } })
  } catch {
    return undefined
  }
  const code = goalExitCode(goal, since)
  if (code === undefined || !goal) return undefined
  process.exitCode = code
  UI.println(
    UI.Style.TEXT_WARNING_BOLD + "!",
    UI.Style.TEXT_NORMAL + `Goal paused${goal.reason ? `: ${goal.reason}` : "."} Resume with /goal resume.`,
  )
  return code === EXIT.goalRounds ? "goal_rounds" : "goal_blocked"
}

/** The text of the last assistant reply of this run, or undefined when there is none. */
function finalAnswer(messages: SessionMessageInfo[]) {
  const last = messages.toReversed().find((message) => message.type === "assistant")
  if (last?.type !== "assistant") return undefined
  return last.content.flatMap((item) => (item.type === "text" ? [item.text] : [])).join("")
}

/** Prints the final answer as JSON on stdout when it matches --output-schema; otherwise exits with 1. */
function answerWithSchema(answer: string | undefined, schema: Record<string, unknown>) {
  const checked = checkAnswer(schema, answer ?? "")
  if ("problem" in checked) {
    process.exitCode = EXIT.error
    UI.error(checked.problem)
    return
  }
  process.stdout.write(JSON.stringify(checked.value) + EOL)
}

/** The run's exit code comes from here alone: the first stored idle marker after this run's prompt. */
function finalError(
  run: { found: boolean; messages: SessionMessageInfo[]; background: boolean },
  state: { failure?: RunError; outcomes: Outcome[] },
) {
  if (state.failure) return state.failure
  if (!run.found) return { type: "unknown", message: "Prompt was not promoted" }
  // A step a spending limit refused ends its turn as succeeded, and the idle wait can end before the event that
  // names the refusal arrives: the transcript has it too.
  const marker = run.messages.findIndex((message) => message.type === "idle")
  const turn = run.background || marker === -1 ? run.messages : run.messages.slice(0, marker)
  const refused = turn.flatMap((message) =>
    message.type === "assistant" && message.error?.type === "budget" ? [message.error] : [],
  )[0]
  if (refused) return refused
  const idles = run.messages.filter((message) => message.type === "idle")
  const recorded = idles.length > 0 ? idles : state.outcomes
  // The first marker closes this prompt's turn. Later ones count only as replies woken by this
  // prompt's background jobs; otherwise they belong to other prompts, possibly from another client.
  const turns = run.background ? recorded : recorded.slice(0, 1)
  const final = turns.find((turn) => turn.outcome !== "succeeded") ?? turns[0]
  if (!final) return { type: "unknown", message: "Session ended without a recorded outcome" }
  if (final.outcome === "succeeded") return
  const fallback = { type: final.outcome === "failed" ? "unknown" : "aborted", message: `Session ${final.outcome}` }
  return final.error ?? state.outcomes.find((turn) => turn.id === final.id)?.error ?? fallback
}

function terminalOutcome(event: Event): Outcome | undefined {
  const id = SessionMessage.ID.fromEvent(event.id)
  if (event.type === "session.execution.succeeded") return { id, outcome: "succeeded" }
  if (event.type === "session.execution.failed") return { id, outcome: "failed", error: event.data.error }
  if (event.type !== "session.execution.interrupted") return undefined
  return {
    id,
    outcome: "interrupted",
    error: { type: "aborted", message: `Session interrupted: ${event.data.reason}` },
  }
}

/** The IDs of the Session's queued and stored items, taken before a command runs so that its new prompt can be told apart. */
/**
 * The queued and the saved items of a session. The queue is read first: an item moves from it to the saved messages,
 * so one that is delivered in between is still found. Read at the same time, both could miss it.
 */
async function promptItems(client: YukiOshiClient, sessionID: string) {
  const queued = await client.session.inbox.list({ sessionID }).catch(() => [])
  const stored = await client.message.list({ sessionID, limit: 200, order: "desc" }).catch(() => ({ data: [] }))
  return { queued, stored: stored.data }
}

async function promptIDs(client: YukiOshiClient, sessionID: string) {
  const { queued, stored } = await promptItems(client, sessionID)
  return new Set<string>([...queued.map((item) => item.id), ...stored.map((message) => message.id)])
}

/** The first user item that a command added after `before` was taken: queued first, then already delivered. */
export async function newPromptID(client: YukiOshiClient, sessionID: string, before: Set<string>) {
  const { queued, stored } = await promptItems(client, sessionID)
  const item = queued.find((entry) => entry.type === "user" && !before.has(entry.id))
  if (item) return item.id
  // Newest first, so the first one that was added is the last match.
  return stored.findLast((message) => message.type === "user" && !before.has(message.id))?.id
}

/** Turns a failed `--command` into the error the run reports; an unknown name lists the commands that exist. */
const MCP_COMMAND_WAIT_MS = 10_000

async function commandError(client: YukiOshiClient, error: unknown, name: string) {
  if (!(error instanceof Error) || error.name !== "CommandNotFoundError") return error
  const known = await client.command
    .list()
    .then((list) => list.data.map((item) => item.name))
    .catch(() => [])
  const hint = known.length ? ` Available commands: ${[...known].sort().join(", ")}.` : ""
  return new Error(`Command not found: "${name}".${hint} Some slash commands, such as /usage, only exist in the terminal UI.`)
}

async function projectedMessages(client: YukiOshiClient, sessionID: string, messageID: string | undefined) {
  if (messageID === undefined) return { found: false, messages: [] as SessionMessageInfo[] }
  const messages: SessionMessageInfo[] = []
  let cursor: string | undefined
  while (true) {
    const page = await client.message.list(
      cursor ? { sessionID, limit: 200, cursor } : { sessionID, limit: 200, order: "desc" },
    )
    for (const message of page.data) {
      if (message.id === messageID) return { found: true, messages: messages.toReversed() }
      messages.push(message)
    }
    cursor = page.cursor.next ?? undefined
    if (!cursor) return { found: false, messages: [] }
  }
}

function renderer(input: Input) {
  const starts = new Map<string, { id: string; timestamp: number }>()
  const tools = new Map<string, Tool>()
  const steps = new Map<string, "started" | "ended">()
  // The session can go idle before the last live events arrive; reconcile prints what they missed.
  const printed = new Map<string, string>()

  // With --output-schema, stdout carries only the JSON answer, so the transcript goes to stderr.
  const out = input.outputSchema ? process.stderr : process.stdout
  const emit = (type: string, timestamp: number, data: Record<string, unknown>) => {
    if (input.format !== "json") return false
    out.write(JSON.stringify({ type, timestamp, sessionID: input.sessionID, ...data }) + EOL)
    return true
  }

  const block = (line: string) => {
    UI.empty()
    UI.println(line)
    UI.empty()
  }

  const text = (
    part: {
      kind: "text" | "reasoning"
      id: string
      messageID: string
      ordinal: number
      text: string
      metadata?: unknown
    },
    start: number,
    end: number,
  ) => {
    if (part.kind === "reasoning" && !input.thinking) return
    const id = key(part.kind, part.messageID, part.ordinal)
    const previous = printed.get(id) ?? ""
    if (printed.has(id) && (previous === part.text || !part.text.startsWith(previous))) return
    printed.set(id, part.text)
    const value = part.text.slice(previous.length)
    const json = {
      id: part.id,
      sessionID: input.sessionID,
      messageID: part.messageID,
      type: part.kind,
      text: value,
      ...(part.kind === "reasoning" ? { metadata: part.metadata } : {}),
      time: { start, end },
    }
    if (emit(part.kind, end, { part: json })) return
    const trimmed = value.trim()
    if (!trimmed) return
    const line = part.kind === "text" ? trimmed : `Thinking: ${trimmed}`
    if (!process.stdout.isTTY) return void out.write(line + EOL)
    block(part.kind === "text" ? line : `${UI.Style.TEXT_DIM}\u001b[3m${line}\u001b[0m${UI.Style.TEXT_NORMAL}`)
  }

  const tool = async (
    partID: string,
    messageID: string,
    item: SessionMessageAssistantTool & { state: { status: "completed" | "error" } },
    metadata: Record<string, unknown>,
    timestamp: number,
  ) => {
    const id = key(messageID, item.id)
    if (printed.has(id)) return
    printed.set(id, "")
    const time = { start: item.time.ran ?? item.time.created, end: item.time.completed ?? timestamp }
    const state =
      item.state.status === "completed"
        ? {
            status: "completed" as const,
            input: item.state.input,
            output: toolOutputText(item.name, item.state.content),
            title: item.name,
            metadata,
            time,
          }
        : { status: "error" as const, input: item.state.input, error: item.state.error.message, metadata, time }
    const part = {
      partID,
      sessionID: input.sessionID,
      messageID,
      type: "tool" as const,
      id: item.id,
      tool: item.name,
      state,
    }
    if (emit("tool_use", timestamp, { part: part satisfies MiniToolPart })) return
    if (item.state.status === "completed") return input.renderTool(item)
    if (item.state.content && toolOutputText(item.name, item.state.content).trim())
      await input.renderTool({
        ...item,
        state: {
          status: "completed",
          input: item.state.input,
          metadata: item.state.metadata,
          content: item.state.content,
        },
      })
    await input.renderToolError(item)
    UI.error(item.state.error.message)
  }

  const step = (type: "step-start" | "step-finish", timestamp: number, id: string, messageID: string, rest: object) => {
    steps.set(messageID, type === "step-start" ? "started" : "ended")
    const part = { id, sessionID: input.sessionID, messageID, type, ...rest }
    return emit(type === "step-start" ? "step_start" : "step_finish", timestamp, { part })
  }

  return {
    error: (error: RunError) => {
      if (!emit("error", Date.now(), { error })) UI.error(error.message)
    },

    waiting: (jobs: Job[]) => {
      const list = jobs.map((job) => ({ id: job.id, kind: job.kind, title: job.title }))
      if (emit("background_wait", Date.now(), { jobs: list })) return
      UI.println(
        UI.Style.TEXT_DIM +
          `waiting for ${jobs.length} background job${jobs.length === 1 ? "" : "s"}` +
          UI.Style.TEXT_NORMAL,
      )
    },

    event: async (event: Event) => {
      const time = "created" in event ? event.created : Date.now()
      if (event.type === "session.retry.scheduled") {
        const retry = {
          messageID: event.data.assistantMessageID,
          attempt: event.data.attempt,
          nextRetryAt: event.data.at,
          error: event.data.error,
        }
        if (emit("retry", time, retry)) return
        UI.println(
          UI.Style.TEXT_WARNING_BOLD + "!",
          UI.Style.TEXT_NORMAL + `retrying (attempt ${retry.attempt}): ${retry.error.message}`,
        )
        return
      }
      // Each retried attempt of a step starts it again.
      if (event.type === "session.step.started" && !steps.has(event.data.assistantMessageID)) {
        const rest = { snapshot: event.data.snapshot }
        if (!step("step-start", time, partID(event.id), event.data.assistantMessageID, rest))
          block(`> ${event.data.agent} · ${event.data.model.id}`)
        return
      }
      if (event.type === "session.step.ended") {
        const data = event.data
        const rest = { reason: data.finish, snapshot: data.snapshot, cost: data.cost, tokens: data.tokens }
        step("step-finish", time, partID(event.id), data.assistantMessageID, rest)
        return
      }
      if (event.type === "session.text.started" || event.type === "session.reasoning.started") {
        const kind = event.type === "session.text.started" ? "text" : "reasoning"
        starts.set(key(kind, event.data.assistantMessageID, event.data.ordinal), {
          id: partID(event.id),
          timestamp: time,
        })
        return
      }
      if (event.type === "session.text.ended" || event.type === "session.reasoning.ended") {
        const kind = event.type === "session.text.ended" ? ("text" as const) : ("reasoning" as const)
        const started = starts.get(key(kind, event.data.assistantMessageID, event.data.ordinal))
        const metadata = event.type === "session.reasoning.ended" ? event.data.native : undefined
        const part = {
          kind,
          messageID: event.data.assistantMessageID,
          ordinal: event.data.ordinal,
          text: event.data.text,
        }
        return text({ ...part, id: started?.id ?? partID(event.id), metadata }, started?.timestamp ?? time, time)
      }
      if (event.type === "session.tool.input.started" || event.type === "session.tool.called") {
        const id = key(event.data.assistantMessageID, event.data.id)
        const current = tools.get(id)
        tools.set(id, {
          id: current?.id ?? partID(event.id),
          timestamp: current?.timestamp ?? time,
          name: event.type === "session.tool.input.started" ? event.data.name : (current?.name ?? "tool"),
          input: event.type === "session.tool.called" ? event.data.input : {},
          raw: current?.raw,
          call:
            event.type === "session.tool.called"
              ? { executed: event.data.executed, state: event.data.native }
              : undefined,
          metadata: {},
        })
        return
      }
      if (
        event.type === "session.tool.input.delta" ||
        event.type === "session.tool.input.ended" ||
        event.type === "session.tool.progress"
      ) {
        const current = tools.get(key(event.data.assistantMessageID, event.data.id))
        if (!current) return
        if (event.type === "session.tool.input.delta") current.raw = (current.raw ?? "") + event.data.delta
        if (event.type === "session.tool.input.ended") current.raw = event.data.text
        if (event.type === "session.tool.progress") current.metadata = event.data.metadata
        return
      }
      if (event.type !== "session.tool.success" && event.type !== "session.tool.failed") return
      const current = tools.get(key(event.data.assistantMessageID, event.data.id)) ?? {
        id: partID(event.id),
        timestamp: time,
        name: "tool",
        input: {},
        metadata: {},
      }
      const call = {
        providerCall: current.call,
        providerResult: { executed: event.data.executed, state: event.data.native },
        rawInput: current.raw,
      }
      const item = {
        type: "tool" as const,
        id: event.data.id,
        name: current.name,
        executed: event.data.executed,
        native: event.data.native ? { ...current.call?.state, ...event.data.native } : current.call?.state,
        time: { created: current.timestamp, ran: current.timestamp, completed: time },
      }
      const success = event.type === "session.tool.success"
      const metadata = success ? { metadata: event.data.metadata, content: event.data.content, ...call } : call
      const state = success
        ? {
            status: "completed" as const,
            input: current.input,
            metadata: event.data.metadata,
            content: event.data.content,
          }
        : {
            status: "error" as const,
            input: current.input,
            metadata: event.data.metadata ?? current.metadata,
            content: event.data.content,
            error: event.data.error,
          }
      return tool(current.id, event.data.assistantMessageID, { ...item, state }, metadata, time)
    },

    reconcile: async (messages: SessionMessageInfo[]) => {
      for (const message of messages) {
        if (message.type !== "assistant") continue
        const timestamp = message.time.completed ?? message.time.created
        const seen = steps.get(message.id)
        const id = (part: string) => projectedPartID(message.id, part)
        if (!seen)
          step("step-start", message.time.created, id("step-start"), message.id, { snapshot: message.snapshot?.start })
        const ordinals = { text: 0, reasoning: 0 }
        for (const item of message.content) {
          if (item.type === "tool") {
            if (item.state.status === "streaming" || item.state.status === "running") continue
            const metadata = { metadata: item.state.metadata, content: item.state.content }
            const done = { ...item, state: item.state }
            await tool(id(`tool-${item.id}`), message.id, done, metadata, timestamp)
            continue
          }
          const ordinal = ordinals[item.type]++
          // A part never printed live and still empty has nothing to show.
          if (!item.text && !printed.has(key(item.type, message.id, ordinal))) continue
          const metadata = item.type === "reasoning" ? item.native : undefined
          text(
            {
              kind: item.type,
              id: id(`${item.type}-${ordinal}`),
              messageID: message.id,
              ordinal,
              text: item.text,
              metadata,
            },
            message.time.created,
            timestamp,
          )
        }
        if (seen !== "ended" && message.finish && message.tokens)
          step("step-finish", timestamp, id("step-finish"), message.id, {
            reason: message.finish,
            snapshot: message.snapshot?.end,
            cost: message.cost ?? 0,
            tokens: message.tokens,
          })
      }
    },
  }
}

/** Whether `signal` settles within `ms`. A rejection counts: the waiter that follows surfaces it. */
function within(signal: Promise<void>, ms: number) {
  return new Promise<boolean>((resolve) => {
    const timer = setTimeout(() => resolve(false), ms)
    const settle = () => {
      clearTimeout(timer)
      resolve(true)
    }
    signal.then(settle, settle)
  })
}

function deferred() {
  const result = Promise.withResolvers<void>()
  result.promise.catch(() => {})
  return result
}

function formAlreadySettled(error: unknown) {
  return !!error && typeof error === "object" && "_tag" in error && error._tag === "FormAlreadySettledError"
}

function key(...parts: Array<string | number>) {
  return parts.join("\u0000")
}

function partID(eventID: string) {
  return `prt_${eventID.replace(/^evt_/, "")}`
}

function projectedPartID(messageID: string, part: string) {
  return `prt_${messageID.replace(/^msg_/, "")}_${part}`
}
