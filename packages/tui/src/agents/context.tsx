import type { AgentInfo, JobInfo } from "@yukioshi/agents/types"
import type { AgentsClient, Connect } from "@yukioshi/agents/api"
import { useRenderer } from "@opentui/solid"
import { onCleanup } from "solid-js"
import { useLocal } from "../context/local"
import { useProject } from "../context/project"
import { useTuiPaths } from "../context/runtime"
import { createSimpleContext } from "../context/helper"
import { useDialog } from "../ui/dialog"
import { DialogAlert } from "../ui/dialog-alert"
import { useToast } from "../ui/toast"
import { runInTerminal } from "../terminal-program"
import { DialogAgentJobs } from "./dialog-jobs"
import { DialogAgentUsage } from "./dialog-usage"
import { formatPlan } from "./format"
import { createAgentSession, type AgentSession } from "./session"
import { runAgentPrompt, type AgentCommandUi } from "./dispatch"
import type { AgentPrompt } from "./prefix"
import { planOpen } from "./open"

export const { use: useAgentSession, provider: AgentsProvider } = createSimpleContext({
  name: "AgentSession",
  init: (props: { connect: Connect; dataDir: string }) => {
    const toast = useToast()
    const session = createAgentSession({
      connect: props.connect,
      dataDir: props.dataDir,
      notify: (notice) => toast.show(notice),
    })
    onCleanup(() => void session.close())
    return session
  },
})

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

/** Runs a `%` prompt and reports back: true when the text was used up. */
export function useAgentPrompt() {
  const session: AgentSession = useAgentSession()
  const toast = useToast()
  const dialog = useDialog()
  const local = useLocal()
  const project = useProject()
  const paths = useTuiPaths()
  const renderer = useRenderer()
  const directory = () => project.instance.directory() || paths.cwd

  async function openTarget(target: string) {
    try {
      const client: AgentsClient = await session.client()
      const [jobs, agents] = await Promise.all([client.call("job.list", { all: true }), client.call("agents.list", {})])
      const plan = planOpen({ target, jobs: jobs as JobInfo[], agents: agents as AgentInfo[], directory: directory() })
      if (!plan.ok) {
        toast.show({ variant: "error", title: "Cannot open", message: plan.message })
        return
      }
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

  return async (prompt: AgentPrompt): Promise<boolean> => {
    try {
      return await runAgentPrompt(prompt, {
        session,
        ui,
        directory: directory(),
        readOnly: local.permission.mode === "plan",
        newId: () => crypto.randomUUID(),
      })
    } catch (error) {
      toast.show({ variant: "error", title: "Agent prompt failed", message: errorMessage(error) })
      return false
    }
  }
}
