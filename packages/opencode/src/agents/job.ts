import path from "node:path"
import type { AgentsSettings } from "./settings"
import type { JobSpec, Policy } from "@yukioshi/agents"
import type { StartRequest } from "./request"

/** The job the backend starts for a start request. The program adds the working folder and policy. */
export function startSpec(
  request: StartRequest,
  context: { readonly cwd: string; readonly policy: Policy; readonly settings: AgentsSettings },
): JobSpec {
  return {
    agent: request.agent ?? "auto",
    prompt: request.prompt,
    cwd: context.cwd,
    worktree: request.worktree ?? false,
    model: request.model ?? null,
    effort: request.effort ?? null,
    title: request.title ?? null,
    policy: context.policy,
    limits: {
      minutes: context.settings.limits.minutes,
      turns: context.settings.limits.turns,
      cost_usd: context.settings.limits.costUsd,
    },
  }
}

/** Whether a job belongs to the project: its working folder or its worktree is inside it. */
export function inProject(job: { readonly cwd: string; readonly worktree: string | null }, directory: string) {
  return within(job.cwd, directory) || (job.worktree !== null && within(job.worktree, directory))
}

function within(folder: string, directory: string) {
  const relative = path.relative(directory, folder)
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
}
