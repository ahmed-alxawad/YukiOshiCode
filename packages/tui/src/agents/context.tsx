import type { AgentInfo, JobInfo } from "@yukioshi/agents/types"
import type { AgentsClient, Connect } from "@yukioshi/agents/api"
import { useRenderer } from "@opentui/solid"
import { onCleanup } from "solid-js"
import { useLocal } from "../context/local"
import { usePermission } from "../context/permission"
import { useProject } from "../context/project"
import { useTuiPaths } from "../context/runtime"
import { createSimpleContext } from "../context/helper"
import { useDialog } from "../ui/dialog"
import { DialogAlert } from "../ui/dialog-alert"
import { useToast } from "../ui/toast"
import { useSDK } from "../context/sdk"
import { runInTerminal } from "../terminal-program"
import { DialogAgentJobs } from "./dialog-jobs"
import { DialogAgentUsage } from "./dialog-usage"
import { formatPlan } from "./format"
import { createAgentSession, type AgentSession } from "./session"
import { runAgentPrompt, type AgentCommandUi, type AgentPromptOutcome, type JobSetup } from "./dispatch"
import type { AgentPrompt } from "./prefix"
import { endJob, planOpen } from "./open"

export const { use: useAgentSession, provider: AgentsProvider } = createSimpleContext({
  name: "AgentSession",
  init: (props: { connect: Connect; dataDir: string }) => {
    const toast = useToast()
    const session = createAgentSession({
      connect: props.connect,
      dataDir: props.dataDir,
      notify: (notice) => toast.show(notice),
    })
    void session.watchRunning()
    onCleanup(() => void session.close())
    return session
  },
})

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

/** Runs a `%` prompt and reports what became of its text. A failure is shown and keeps the text. */
export function useAgentPrompt(sessionID: () => string | undefined) {
  const session: AgentSession = useAgentSession()
  const toast = useToast()
  const dialog = useDialog()
  const local = useLocal()
  const permission = usePermission()
  const project = useProject()
  const paths = useTuiPaths()
  const renderer = useRenderer()
  const sdk = useSDK()
  const directory = () => project.instance.directory() || paths.cwd

  async function readSetup(): Promise<JobSetup> {
    const agent = local.agent.current()
    if (!agent) throw new Error("No agent is selected, so the policy of a job is not known.")
    const { data, error } = await sdk.client.agents.setup({ agent: agent.name, sessionID: sessionID() })
    if (!data) throw new Error(setupErrorMessage(error))
    return data
  }

  async function openTarget(target: string) {
    try {
      const client: AgentsClient = await session.client()
      const [jobs, agents] = await Promise.all([client.call("job.list", { all: true }), client.call("agents.list", {})])
      const plan = planOpen({ target, jobs: jobs as JobInfo[], agents: agents as AgentInfo[], directory: directory() })
      if (!plan.ok) {
        toast.show({ variant: "error", title: "Cannot open", message: plan.message })
        return
      }
      if (plan.stopJob) await endJob(client, plan.stopJob)
      dialog.clear()
      await runInTerminal({ renderer, command: plan.program, args: plan.args, cwd: plan.cwd })
    } catch (error) {
      toast.show({ variant: "error", title: "Could not open the agent", message: errorMessage(error) })
    }
  }

  const showJobs = () => {
    dialog.replace(() => <DialogAgentJobs session={session} onOpen={(job) => void openTarget(job.id)} />)
  }

  const ui: AgentCommandUi = {
    notify: (notice) => toast.show(notice),
    usage: (reports) => dialog.replace(() => <DialogAgentUsage reports={reports} />),
    plan: (plan) => dialog.replace(() => <DialogAlert title="Agent plan" message={formatPlan(plan)} />),
    jobs: showJobs,
    open: (target) => (target === "" ? showJobs() : void openTarget(target)),
  }

  return async (prompt: AgentPrompt, attachments: boolean): Promise<AgentPromptOutcome> => {
    try {
      return await runAgentPrompt(prompt, {
        session,
        ui,
        directory: directory(),
        sessionID: sessionID(),
        mode: permission.mode,
        attachments,
        setup: readSetup,
        newId: () => crypto.randomUUID(),
      })
    } catch (error) {
      toast.show({ variant: "error", title: "Agent prompt failed", message: errorMessage(error) })
      return "kept"
    }
  }
}

function setupErrorMessage(error: unknown) {
  const message = (error as { message?: unknown } | undefined)?.message
  return typeof message === "string" ? message : "The agent job setup could not be read from the server."
}
