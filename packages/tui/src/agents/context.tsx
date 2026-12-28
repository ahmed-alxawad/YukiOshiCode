import { plainNotice } from "./format"
import { plain } from "@yukioshi/core/background-agents/format"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"
import { activeJobs, listJobs } from "@yukioshi/core/background-agents/list"
import type { AgentInfo, Plan, UsageReport } from "@yukioshi/agents/types"
import type { AgentsClient, Connect } from "@yukioshi/agents/api"
import { useRenderer } from "@opentui/solid"
import { CliRenderEvents } from "@opentui/core"
import { watchUsageStream } from "@yukioshi/agents/usage-watch"
import { onCleanup, useContext } from "solid-js"
import { useToast } from "../ui/toast"
import { useDialog } from "../ui/dialog"
import { DialogAlert } from "../ui/dialog-alert"
import { DialogConfirm } from "../ui/dialog-confirm"
import { createSimpleContext } from "../context/helper"
import type { SessionPermissionMode } from "../context/session-permission-mode"
import { runInTerminal } from "../terminal-program"
import { DialogAgentJobs } from "./dialog-jobs"
import { DialogAgentUsage } from "./dialog-usage"
import { formatPlan } from "./format"
import { jobsToStop, stopAllMessage, subagentsToStop } from "./jobs-model"
import { useData } from "../context/data"
import { useClient } from "../context/client"
import { checkInMinutes, createCheckIns } from "./checkins"
import { useConfig } from "../config"
import { createAgentSession } from "./session"
import { backendModeOf, runAgentPrompt, type AgentCommandUi, type AgentPromptOutcome, type JobSetup, type TrustAnswer } from "./dispatch"
import type { AgentHost } from "./host"
import { followJobs, noticeOfEvent } from "./host"
import type { AgentPrompt } from "./prefix"
import { handOver, planOpen, startProblem } from "./open"
import { createUsageStore, startUsageMonitor } from "./usage-monitor"

/**
 * The agents of the session. The host is the server side of the feature (see host.ts); the session
 * starts its backend with the host's `background_agents` settings, and job events become notices.
 */
export const { use: useAgentSession, provider: AgentsProvider, context: AgentsContext } = createSimpleContext({
  name: "AgentSession",
  init: (props: { connect: Connect; dataDir: string; host: AgentHost }) => {
    const toast = useToast()
    // This provider sits above the dialogs: a component below them sets how the user is asked (see useAgentPrompt).
    const ask: { restart?: (message: string) => Promise<boolean> } = {}
    const session = createAgentSession({
      connect: props.connect,
      dataDir: props.dataDir,
      notify: (notice) => toast.show(plainNotice(notice)),
      backend: () => props.host.backend(),
      // The job notices come from the server's job events below, once for each change.
      jobNotices: false,
      confirmRestart: async (message) => (await ask.restart?.(message)) ?? false,
    })
    // Nothing is subscribed or watched while the feature is off: the server then keeps no listener for the TUI.
    // Check-in notes are off unless `agent_checkins` is on: then a timer is the only addition, and it shows notes only.
    // Read here, under the providers: the usage watch below starts from a timer, where no context can be looked up.
    const config = useConfig()
    const minutes = checkInMinutes(config.data.agent_checkins)
    const checkIns = minutes === undefined ? undefined : createCheckIns(minutes, (notice) => toast.show(plainNotice(notice)))
    const checkTimer = checkIns ? setInterval(() => checkIns.tick(Date.now()), 60_000) : undefined
    const stopFollowing = followJobs(props.host, session, (event) => {
      const notice = noticeOfEvent(event)
      if (notice) toast.show(plainNotice(notice))
      checkIns?.observe(event.job, Date.now())
    })
    // The usage watch of this window: on only with background agents and the usage_monitor setting (default on).
    // It connects passively (never starts a backend, never asks an older one to finish), and it starts only once the
    // first frame is out, so opening the window draws before any backend is asked.
    const usage = createUsageStore()
    const renderer = useRenderer()
    let stopUsage = () => {}
    let usageTimer: ReturnType<typeof setTimeout> | undefined
    const startUsage = () => {
      stopUsage = startUsageMonitor({
        enabled: config.data.usage_monitor?.enabled !== false,
        backgroundAgents: () => props.host.enabled(),
        // The stream connects on its own and waits while no backend runs (not_running), without starting one.
        client: async () => ({
          watchUsage: (request) => watchUsageStream({ dataDir: props.dataDir, startIfMissing: false }, request),
        }),
        store: usage,
        notify: (notice) => toast.show(plainNotice(notice)),
      })
    }
    const afterFirstFrame = () => {
      usageTimer = setTimeout(startUsage, 0)
    }
    renderer.once(CliRenderEvents.FRAME, afterFirstFrame)
    onCleanup(() => {
      if (checkTimer) clearInterval(checkTimer)
      renderer.off(CliRenderEvents.FRAME, afterFirstFrame)
      if (usageTimer) clearTimeout(usageTimer)
      stopUsage()
      void stopFollowing.then((stop) => stop())
      void session.close()
    })
    return { session, host: props.host, ask, usage }
  },
})

/** The agents of the session when the provider is above, undefined otherwise: prompts then stay ordinary text. */
export function useOptionalAgentSession() {
  return useContext(AgentsContext)
}

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

export type AgentPromptInput = {
  sessionID: () => string | undefined
  directory: () => string
  mode: () => SessionPermissionMode
  /** The agent of the session. Undefined when none is selected, so no job can start. */
  agent: () => string | undefined
  attachments: () => boolean
}

/** Runs a `%` prompt and reports what became of its text. A failure is shown and keeps the text. */
export function useAgentPrompt(input: AgentPromptInput) {
  const { session, host, ask, usage } = useAgentSession()
  const toast = useToast()
  const dialog = useDialog()
  // Enter on the dialog takes "Wait" first: ending running work is never one stray key away.
  ask.restart = (message) =>
    new Promise<boolean>((resolve) => {
      dialog.replace(
        () => (
          <DialogConfirm
            title="Restart the agent backend now?"
            message={plain(message)}
            label={{ confirm: "Restart now", cancel: "Wait" }}
            onConfirm={() => resolve(true)}
            onCancel={() => resolve(false)}
            initial="cancel"
          />
        ),
        () => resolve(false),
      )
    })
  const renderer = useRenderer()
  const data = useData()
  const sdk = useClient()

  async function readSetup(): Promise<JobSetup> {
    const agent = input.agent()
    if (!agent) throw new Error("No agent is selected, so the policy of a job is not known.")
    return host.setup(agent, input.sessionID())
  }

  /** Asks once whether the folder is trusted and saves a yes, as `yukioshi trust` does. */
  async function askTrust(): Promise<TrustAnswer> {
    const root = await ProjectTrust.resolveRoot(input.directory())
    if (root === (await ProjectTrust.canonical(Global.Path.home))) return "home"
    // Enter takes "Not now" first: trust is never given by a stray key.
    const yes = await new Promise<boolean>((resolve) => {
      dialog.replace(
        () => (
          <DialogConfirm
            title="Trust this project?"
            message={plain(
              `${root}\n\nAgents can then work here in the background. The project's own hooks, plugins, MCP servers, formatters and language servers may run too. Say yes only if you know where the project comes from. Undo it with \`yukioshi trust --revoke\`.`,
            )}
            label={{ confirm: "Trust", cancel: "Not now" }}
            onConfirm={() => resolve(true)}
            onCancel={() => resolve(false)}
            initial="cancel"
          />
        ),
        () => resolve(false),
      )
    })
    if (!yes) return "refused"
    await ProjectTrust.grant(root, Global.Path.state)
    return "trusted"
  }

  async function openTarget(target: string) {
    try {
      const client: AgentsClient = await session.client()
      const [{ jobs }, agents] = await Promise.all([listJobs(client), client.call("agents.list", {})])
      // An id of a job older than the list is still found.
      if (!jobs.some((job) => job.id === target)) {
        const found = await client.call("job.get", { job: target }).catch(() => undefined)
        if (found?.id === target) jobs.push(found)
      }
      const plan = await planOpen({
        target,
        jobs,
        agents: agents as AgentInfo[],
        directory: input.directory(),
        client,
      })
      if (!plan.ok) {
        toast.show(plainNotice({ variant: "error", title: "Cannot open", message: plan.message }))
        return
      }
      // A program or folder that cannot be used is reported before anything is stopped or asked.
      const problem = await startProblem(plan)
      if (problem) {
        toast.show(plainNotice({
          variant: "error",
          title: "Could not open the agent",
          message: `${plan.label} cannot start: ${problem}. Fix that, then open it again. The job was not changed.`,
        }))
        return
      }
      const hand = async () => {
        // The agent's terminal takes the screen; the TUI comes back when the agent's program exits, however it exits.
        const outcome = await handOver({
          client,
          plan,
          policy: async () => (await readSetup()).policy,
          run: (job) => runInTerminal({ renderer, command: job.program, args: job.args, cwd: job.cwd }),
          leaveDialog: () => dialog.clear(),
        })
        if (!outcome.ok) toast.show(plainNotice({ variant: "error", title: "Could not open the agent", message: outcome.message }))
      }
      // A job that is idle under the structured protocol holds its session: it is stopped before the hand-over, so ask first.
      if (plan.stopJob) {
        dialog.replace(() => (
          <DialogConfirm
            title="Stop the job and open it?"
            message="The job holds its session until it is stopped. It ends here and its work so far stays."
            onConfirm={() => void hand()}
            onCancel={() => dialog.clear()}
          />
        ))
        return
      }
      await hand()
    } catch (error) {
      toast.show(plainNotice({ variant: "error", title: "Could not open the agent", message: errorMessage(error) }))
    }
  }

  const showJobs = () => {
    dialog.replace(() => (
      <DialogAgentJobs session={session} setup={readSetup} onOpen={(job) => void openTarget(job.id)} />
    ))
  }

  /**
   * Stops every job that has not ended and every running subagent of the current session, after one confirmation
   * that says how many of each. Both lists are read again at the key press, so an ended job or subagent is not
   * counted. Nothing stops before the user confirms.
   */
  async function stopAll() {
    try {
      const client: AgentsClient = await session.client()
      const jobs = jobsToStop(await activeJobs(client))
      const current = input.sessionID()
      const subagents = current === undefined ? [] : subagentsToStop(subagentSessions(), current)
      if (jobs.length === 0 && subagents.length === 0) {
        toast.show(plainNotice({ variant: "info", title: "No running agents", message: "Every agent job and subagent has already ended." }))
        return
      }
      const count = { jobs: jobs.length, subagents: subagents.length }
      dialog.replace(() => (
        <DialogConfirm
          title="Stop all agents?"
          message={stopAllMessage(count)}
          onConfirm={() => void stopAllNow(client, jobs, subagents)}
          onCancel={() => dialog.clear()}
        />
      ))
    } catch (error) {
      toast.show(plainNotice({ variant: "error", title: "Could not stop the agents", message: errorMessage(error) }))
    }
  }

  /** The sessions with their status, as the subagents tab reads them. */
  function subagentSessions() {
    return data.session.list().map((item) => ({
      id: item.id,
      parentID: item.parentID,
      status: data.session.status(item.id),
    }))
  }

  /**
   * Each job and each subagent is stopped on its own, so one that fails does not keep the others running. A
   * subagent is interrupted the same way the subagents tab interrupts one.
   */
  async function stopAllNow(client: AgentsClient, jobs: string[], subagents: string[]) {
    dialog.clear()
    const results = await Promise.allSettled([
      ...jobs.map((job) => client.call("job.stop", { job })),
      ...subagents.map((sessionID) => sdk.api.session.interrupt({ sessionID })),
    ])
    const failedJobs = results.slice(0, jobs.length).filter((result) => result.status === "rejected").length
    const failedSubagents = results.slice(jobs.length).filter((result) => result.status === "rejected").length
    if (failedJobs === 0 && failedSubagents === 0) {
      toast.show(plainNotice({
        variant: "info",
        title: "Agents stopped",
        message: `${jobs.length} job${jobs.length === 1 ? "" : "s"} and ${subagents.length} subagent${subagents.length === 1 ? "" : "s"} stopped. Their work so far stays.`,
      }))
      return
    }
    const parts: string[] = []
    if (failedJobs > 0) parts.push(`${failedJobs} of ${jobs.length} jobs`)
    if (failedSubagents > 0) parts.push(`${failedSubagents} of ${subagents.length} subagents`)
    toast.show(plainNotice({
      variant: "error",
      title: "Some agents did not stop",
      message: `${parts.join(" and ")} could not be stopped. Open the jobs list or the subagents tab to see their state.`,
    }))
  }

  const ui: AgentCommandUi = {
    notify: (notice) => toast.show(plainNotice(notice)),
    usage: (reports: UsageReport[]) => dialog.replace(() => <DialogAgentUsage reports={reports} costs={usage.costs()} />),
    plan: (plan: Plan) => dialog.replace(() => <DialogAlert title="Agent plan" message={formatPlan(plan)} />),
    jobs: showJobs,
    open: (target) => (target === "" ? showJobs() : void openTarget(target)),
  }

  const run = async (prompt: AgentPrompt): Promise<AgentPromptOutcome> => {
    try {
      return await runAgentPrompt(prompt, {
        session,
        ui,
        directory: input.directory(),
        sessionID: input.sessionID(),
        watchedUsage: () => usage.reports(),
        mode: backendModeOf(input.mode()),
        attachments: input.attachments(),
        setup: readSetup,
        trust: askTrust,
        newId: () => crypto.randomUUID(),
      })
    } catch (error) {
      toast.show(plainNotice({ variant: "error", title: "Agent prompt failed", message: errorMessage(error) }))
      return "kept"
    }
  }
  return Object.assign(run, { jobs: showJobs, stopAll })
}
