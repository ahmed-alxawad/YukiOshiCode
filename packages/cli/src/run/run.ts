import { Service, type Endpoint } from "@yukioshi/client/effect/service"
import { OpenCode, type OpenCodeClient, type SessionMessageAssistantTool } from "@yukioshi/client/promise"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { noTimeoutFetch } from "@yukioshi/util/no-timeout-fetch"
import { constants } from "node:fs"
import { open } from "node:fs/promises"
import { EOL } from "node:os"
import path from "node:path"
import { readStdin, readStdinIfReady } from "../util/io"
import { ServerConnection } from "../services/server-connection"
import {
  createWorktreeLocation,
  parseSessionTargetModel,
  resolveSessionTarget,
  type SessionTarget,
} from "../session-target"
import { toolInlineInfo } from "@yukioshi/tui/mini/tool"
import { runNonInteractivePrompt } from "./noninteractive"
import { UI } from "./ui"
import { Env } from "../env"
import { errorMessage } from "../util/error"
import { EXIT, readOutputSchema } from "./outcome"
import { PromptLineError, runPrompts, type PromptResult } from "./prompts"
import { trustedPwd } from "./pwd"
import { resolveRunAgent } from "./agent-check"
import { printInstructionNotice } from "./instruction-notice"

export type RunCommandInput = {
  server: ServerConnection.Resolved
  message: string[]
  /** `--command <name>`: runs this slash command with the message as its arguments. */
  command?: string
  continue?: boolean
  session?: string
  fork?: boolean
  worktree?: string | true
  model?: string
  agent?: string
  /** `stream-json` prints the same JSON lines as `json`. */
  format: "default" | "json" | "stream-json"
  file: string[]
  title?: string
  archived?: boolean
  thinking?: boolean
  auto?: boolean
  verify?: boolean
  skipVerify?: boolean
  summary?: boolean
  mode?: "manual" | "auto" | "auto-all" | "plan" | "review"
  maxTurns?: number
  maxCost?: number
  /** `--timeout <seconds>`: stops the run cleanly after this many seconds (exit code 7); 0 or undefined means none. */
  timeout?: number
  /** Inline JSON Schema, or a file that holds one, which the final answer must match. */
  outputSchema?: string
  /** `--attach` with `--dir`: the directory on the remote server, which is not a local path. */
  directory?: string
  /** `--variant`: the model variant, which overrides the one in `--model`. */
  variant?: string
}

type FilePart = { text: string } | { attachment: { uri: string; name: string } }

type Prepared = {
  directory: string
  message: string
  files: FilePart[]
  auto: boolean
  mode?: RunCommandInput["mode"]
  maxTurns?: number
  maxCost?: number
  outputSchema?: Record<string, unknown>
}

class RunTargetError extends Error {
  constructor(
    message: string,
    readonly sessionID?: string,
  ) {
    super(message)
  }
}

const ATTACH_FILE_MAX_BYTES = 10 * 1024 * 1024
const PIPED_INPUT_GRACE_MS = 1000

/** `signal` aborts on SIGINT or SIGTERM; the run then cancels its Session and background jobs and returns. */
export function runNonInteractive(input: RunCommandInput, signal: AbortSignal) {
  return run(input, signal).catch((error) => reportRunError(input, errorMessage(error)))
}

async function run(input: RunCommandInput, signal: AbortSignal) {
  if (input.fork && !input.continue && !input.session) fail("--fork requires --continue or --session")
  if (input.worktree !== undefined && (input.continue || input.session))
    fail("--worktree starts a new session and cannot be combined with --continue or --session")
  if (input.command !== undefined && input.outputSchema !== undefined)
    fail("--output-schema cannot be used with --command")
  const localDirectory = trustedPwd(process.env.PWD, process.cwd())
  const options = await runOptions(input, localDirectory)
  // Files and the output schema are read here; the session folder may be on the remote server.
  const directory = input.directory ?? localDirectory
  const argument = input.message.join(" ") || undefined
  // With a message argument, stdin is extra context: a shell pipe is read in full, but the open, silent
  // stdin that spawn's default stdio gives a child must not hold the run.
  const piped = process.stdin.isTTY
    ? undefined
    : argument
      ? await readStdinIfReady(PIPED_INPUT_GRACE_MS, signal)
      : await readStdin(signal)
  if (signal.aborted) return
  const message = mergeInput(argument, piped)
  // A command may run with no arguments at all.
  if (!message?.trim() && input.command === undefined) fail("You must provide a message")
  const files = await Promise.all(input.file.map((file) => prepareFile(file, localDirectory)))
  if (signal.aborted) return
  // Only a local folder: its instruction files are decided by this machine's trust state.
  if (input.directory === undefined) await printInstructionNotice(localDirectory, Global.Path.state)
  return execute(input, { directory, message: message ?? "", files, ...options }, input.server.endpoint, signal)
}

type Limits = Pick<Prepared, "auto" | "mode" | "maxTurns" | "maxCost" | "outputSchema"> & { maxCostOfRun?: number }
type OpenSession = { client: OpenCodeClient; target: SessionTarget; runWaitMs?: number }
type Turn = { message: string; command?: string; files: FilePart[] }

function makeClient(endpoint: Endpoint) {
  return OpenCode.make({
    baseUrl: endpoint.url,
    headers: Service.headers(endpoint),
    // Bun's default five-minute deadline terminates the event stream used by long-running sessions.
    fetch: noTimeoutFetch,
  })
}

async function execute(input: RunCommandInput, prepared: Prepared, endpoint: Endpoint, signal: AbortSignal) {
  const client = makeClient(endpoint)
  const session = await openSession(input, client, prepared.directory, prepared.message)
  if (!session) return
  // `yukioshi run "/name args"` runs the command when the server knows it; any other text is still a prompt.
  const slash =
    input.command === undefined ? await slashCommand(client, session.target.location, prepared.message) : undefined
  await sendPrompt(
    input,
    session,
    prepared,
    {
      message: [slash?.args ?? prepared.message, ...prepared.files.flatMap((file) => ("text" in file ? [file.text] : []))].join("\n\n"),
      command: input.command ?? slash?.name,
      files: prepared.files,
    },
    signal,
  )
}

/** Resolves the run's session, title and background wait: the part of a run that happens once, before its prompt. */
async function openSession(
  input: RunCommandInput,
  client: OpenCodeClient,
  directory: string,
  firstMessage: string,
): Promise<OpenSession | undefined> {
  const location = { directory }
  const explicit = parseRunModel(input.model)
  const variant = input.variant ?? explicit?.variant
  const agent = input.agent === undefined ? undefined : await resolveRunAgent(client, directory, input.agent)
  const worktree =
    input.worktree === undefined
      ? undefined
      : await createWorktreeLocation({
          client,
          location,
          name: input.worktree === true ? undefined : input.worktree,
        })
  if (worktree)
    process.stderr.write(
      `Using worktree ${path.basename(worktree.root)}${worktree.branch ? ` (${worktree.branch})` : ""}${EOL}`,
    )
  const target = await resolveSessionTarget({
    client,
    location: worktree ? { directory: worktree.directory } : location,
    continue: input.continue,
    session: input.session,
    fork: input.fork,
    model: explicit
      ? { providerID: explicit.model.providerID, id: explicit.model.modelID, variant }
      : undefined,
    agent,
    environment: input.server.service ? Env.session() : undefined,
    prepare: async (next) => {
      if (variant && !next.model)
        throw new RunTargetError("Cannot select a variant before selecting a model", next.session?.id)
      return { model: next.model && variant ? { ...next.model, variant } : next.model, agent: next.agent }
    },
  }).catch((error) => {
    if (!(error instanceof RunTargetError)) throw error
    reportRunError(input, error.message, error.sessionID)
    return undefined
  })
  if (!target) return undefined
  const title =
    !target.resume && input.title !== undefined
      ? input.title || firstMessage.slice(0, 50) + (firstMessage.length > 50 ? "..." : "")
      : undefined
  // Archive before the first prompt is admitted, so the run never reaches an inbox as working or finished.
  const archived = input.archived && (!target.resume || input.fork) ? true : undefined
  if (title !== undefined || archived) {
    await client.session.update({ sessionID: target.session.id, title, archived })
  }
  return { client, target, runWaitMs: await backgroundRunWait(client, location) }
}

/** One prompt of a run: the same call whether it is the run's only prompt or one of a stream's. */
async function sendPrompt(
  input: RunCommandInput,
  session: OpenSession,
  limits: Limits,
  turn: Turn,
  signal: AbortSignal,
  onFinish?: (result: { exitCode: number; cost: number }) => void,
) {
  const { client, target, runWaitMs } = session
  await runNonInteractivePrompt({
    client,
    runWaitMs,
    command: turn.command,
    sessionID: target.session.id,
    location: target.location,
    message: turn.message,
    files: turn.files.flatMap((file) => ("attachment" in file ? [file.attachment] : [])),
    agent: target.agent,
    model: target.model,
    thinking: input.thinking ?? false,
    format: input.format === "stream-json" ? "json" : input.format,
    auto: limits.auto,
    mode: limits.mode,
    maxTurns: limits.maxTurns,
    maxCost: limits.maxCost,
    maxCostOfRun: limits.maxCostOfRun,
    timeoutMs: input.timeout ? input.timeout * 1000 : undefined,
    outputSchema: limits.outputSchema,
    verify: input.verify ?? false,
    skipVerify: input.skipVerify ?? false,
    summary: input.summary ?? true,
    standalone: input.server.standalone ?? false,
    signal,
    renderTool: (part) => renderTool(part, target.location.directory),
    renderToolError: (part) => renderToolError(part, target.location.directory),
    reportError: (error) => reportRunError(input, errorMessage(error), target.session.id),
    onFinish,
  }).catch((error) => reportRunError(input, errorMessage(error), target.session.id))
}

/** Raised when a stream's session cannot be opened; the error has been reported, so no prompt runs. */
class SessionNotOpened extends Error {}

/**
 * `run --input-format stream-json` and `batch`: the prompts run one after another in one session, each as one turn
 * of the same path a single `run` takes. Flags, permissions and directory are the command's, never a line's.
 */
export async function runPromptStream(
  input: RunCommandInput,
  prompts: AsyncIterable<string> | Iterable<string>,
  signal: AbortSignal,
) {
  if (input.fork && !input.continue && !input.session) fail("--fork requires --continue or --session")
  if (input.worktree !== undefined && (input.continue || input.session))
    fail("--worktree starts a new session and cannot be combined with --continue or --session")
  if (input.command !== undefined || input.outputSchema !== undefined || input.file.length > 0 || input.message.length > 0)
    fail("Prompts come from the input here: --command, --output-schema, --file and a message cannot be used with them")
  const localDirectory = trustedPwd(process.env.PWD, process.cwd())
  const limits = await runOptions(input, localDirectory)
  const directory = input.directory ?? localDirectory
  const client = makeClient(input.server.endpoint)
  // The session opens with the first prompt, so a stream that fails on its first line creates nothing.
  let session: OpenSession | undefined
  const runOne = async (prompt: string, budget: { maxCost?: number }): Promise<PromptResult> => {
    if (!session) {
      session = await openSession(input, client, directory, prompt)
      if (!session) throw new SessionNotOpened()
    }
    let result: PromptResult | undefined
    await sendPrompt(input, session, { ...limits, maxCost: budget.maxCost, maxCostOfRun: limits.maxCost }, { message: prompt, files: [] }, signal, (done) => {
      result = done
    })
    // A prompt that ended without a finish (an error, or an interruption) counts as a failed one.
    return result ?? { exitCode: EXIT.error, cost: 0 }
  }
  try {
    process.exitCode = await runPrompts({ prompts, signal, maxCost: limits.maxCost, runOne })
  } catch (error) {
    if (error instanceof PromptLineError) reportRunError(input, error.message)
    else if (!(error instanceof SessionNotOpened)) throw error
  }
}

/** Splits "/name arguments" into its parts; text that does not start like a command name is not one. */
export function parseSlashCommand(message: string) {
  const match = /^\/([A-Za-z][\w:-]*)(?:\s+([\s\S]*))?$/.exec(message.trim())
  return match ? { name: match[1]!, args: match[2] ?? "" } : undefined
}

/**
 * A slash command the server knows, read from its message, or undefined. Anything else, including a command this
 * server does not have, is left as the prompt it always was, so that the model still receives it.
 */
export async function slashCommand(
  client: OpenCodeClient,
  location: { directory: string } | undefined,
  message: string,
) {
  const parsed = parseSlashCommand(message)
  if (!parsed) return undefined
  // Commands belong to a folder: without the run's location the server would answer for its own.
  const known = await client.command
    .list({ location })
    .then((list) => list.data.map((item) => item.name))
    .catch(() => [] as string[])
  return known.includes(parsed.name) ? parsed : undefined
}

/** The limits and permission choices of one run, checked before anything is sent. */
async function runOptions(input: RunCommandInput, directory: string) {
  if (input.maxTurns !== undefined && (!Number.isInteger(input.maxTurns) || input.maxTurns <= 0))
    fail("--max-turns must be a positive whole number")
  if (input.maxCost !== undefined && !(input.maxCost > 0)) fail("--max-cost must be a positive number of dollars")
  // --auto approves in this process whatever is asked, so it goes with no mode that wants a say of its own.
  if (input.mode !== undefined && input.mode !== "auto-all" && input.auto)
    fail(`--mode ${input.mode} cannot be combined with --auto`)
  const auto = input.mode === "auto-all" || (input.auto ?? false)
  // --auto is auto-all on the server too, so that subagent sessions get it.
  const mode = input.mode ?? (input.auto ? ("auto-all" as const) : undefined)

  const outputSchema =
    input.outputSchema === undefined ? undefined : await readOutputSchema(input.outputSchema, directory)
  return { auto, mode, maxTurns: input.maxTurns, maxCost: input.maxCost, outputSchema }
}

/**
 * How long a one-off run waits for background shell commands before it stops them, from the server's config. Off
 * unless background_shell is on in the config; the default is 60 seconds.
 */
async function backgroundRunWait(
  client: OpenCodeClient,
  location: { directory: string },
): Promise<number | undefined> {
  const entries = await client.config.get({ location }).catch(() => [])
  // A reply that is not the list of config entries means no setting; the run must not stop over it.
  if (!Array.isArray(entries)) return undefined
  // The last file that sets the key wins, as in the server's config.
  const settings = entries.flatMap((entry) =>
    entry.type === "document" && entry.info.background_shell !== undefined ? [entry.info.background_shell] : [],
  )
  const shell = settings[settings.length - 1]
  if (shell?.enabled !== true) return undefined
  return (shell.run_wait_seconds ?? 60) * 1000
}

export function mergeInput(message: string | undefined, piped: string | undefined) {
  if (!message) return piped || undefined
  if (!piped) return message
  return message + "\n" + piped
}

export function parseRunModel(value?: string) {
  const ref = parseSessionTargetModel(value)
  if (!ref) return
  return {
    model: { providerID: ref.providerID, modelID: ref.id },
    variant: ref.variant,
  }
}

async function prepareFile(input: string, directory: string): Promise<FilePart> {
  const file = path.resolve(directory, input)
  // A FIFO must reach the regular-file check without waiting for a writer.
  const handle = await open(file, process.platform === "win32" ? "r" : constants.O_RDONLY | constants.O_NONBLOCK).catch(
    () => fail(`File not found: ${input}`),
  )
  try {
    const stat = await handle.stat()
    if (!stat.isFile() || stat.size > ATTACH_FILE_MAX_BYTES)
      fail(`Cannot attach a directory, special file, or file larger than 10 MiB: ${input}`)
    const content = Buffer.alloc(Number(stat.size))
    let offset = 0
    while (offset < content.length) {
      const read = await handle.read(content, offset, content.length - offset, offset)
      if (read.bytesRead === 0) break
      offset += read.bytesRead
    }
    const bytes = content.subarray(0, offset)
    const detected = FSUtil.mimeType(file)
    const text = bytes.toString("utf8")
    const mime =
      detected.startsWith("image/") || detected === "application/pdf"
        ? detected
        : !isBinaryContent(bytes) && Buffer.from(text, "utf8").equals(bytes)
          ? "text/plain"
          : detected
    const name = path.basename(file)
    if (mime === "text/plain") return { text: `<file name="${name}">\n${text}\n</file>` }
    return { attachment: { uri: `data:${mime};base64,${bytes.toString("base64")}`, name } }
  } finally {
    await handle.close()
  }
}

function isBinaryContent(bytes: Uint8Array) {
  if (bytes.length === 0) return false
  if (bytes.includes(0)) return true
  return bytes.reduce((count, byte) => count + Number(byte < 9 || (byte > 13 && byte < 32)), 0) / bytes.length > 0.3
}

async function renderTool(part: SessionMessageAssistantTool, directory: string) {
  const info = toolInlineInfo(part, directory)
  if (info.mode === "block") {
    UI.empty()
    UI.println(UI.Style.TEXT_NORMAL + info.icon, UI.Style.TEXT_NORMAL + info.title)
    if (info.body?.trim()) UI.println(info.body)
    UI.empty()
    return
  }
  UI.println(
    UI.Style.TEXT_NORMAL + info.icon,
    UI.Style.TEXT_NORMAL + info.title,
    info.description ? UI.Style.TEXT_DIM + info.description + UI.Style.TEXT_NORMAL : "",
  )
}

async function renderToolError(part: SessionMessageAssistantTool, directory: string) {
  const info = toolInlineInfo(part, directory)
  UI.println(UI.Style.TEXT_NORMAL + "✗", UI.Style.TEXT_NORMAL + `${info.title} failed`)
}

export function reportRunError(input: Pick<RunCommandInput, "format">, message: string, sessionID?: string) {
  process.exitCode = 1
  if (input.format === "json" || input.format === "stream-json") {
    process.stdout.write(
      JSON.stringify({
        type: "error",
        timestamp: Date.now(),
        sessionID: sessionID ?? "",
        error: { type: "unknown", message },
      }) + "\n",
    )
    return
  }
  UI.error(message)
}

function fail(message: string): never {
  throw new Error(message)
}
