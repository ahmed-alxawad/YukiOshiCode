import { Effect } from "effect"
import type { AgentsClient, Answer, JobInfo, JobSpec, Network, PlanRequest, Policy } from "@yukioshi/agents"
import * as Actions from "./actions.js"
import { inProject, startSpec } from "./job.js"
import type { Request } from "./request.js"
import type { Settings } from "./interface.js"
import { NOT_PAUSED, refusalWhilePaused, type PauseState } from "./pause.js"

export interface RunContext {
  readonly client: AgentsClient
  readonly directory: string
  readonly settings: Settings
  /** Whether the project is trusted: its jobs get the job tools by default only then. */
  readonly trusted?: boolean
  /** The policy of a job, with the network level it names (the setting when none). Computed by the program, never taken from a caller. */
  readonly policyFor: (network?: Network) => Effect.Effect<Policy, Error>
  /** The network level the user named for a message or a resume; `widen` when they also confirmed a wider one. */
  readonly laterTurn?: { readonly network: Network; readonly widen: boolean }
  /** Stops a wait when the caller goes away. */
  readonly signal?: AbortSignal
  /** Called after a job has started, for example to tell the user when it needs an answer. */
  readonly started?: (job: string, after: number) => void
  /** False when the caller is not the user (no terminal): an answer to a job's question is refused. Default true. */
  readonly canAnswer?: boolean
  /** The user's pause, read by the caller. Missing means not paused. Checked here, so the model's tool and stdin obey it too. */
  readonly pause?: PauseState
}

/** Every request that the command, the stdin mode and the model tool can make. */
export function run(context: RunContext, request: Request): Effect.Effect<unknown, Error> {
  return Effect.gen(function* () {
    const paused = refusalWhilePaused(request.action, context.pause ?? NOT_PAUSED)
    if (paused !== undefined) return yield* Effect.fail(new Error(paused))
    switch (request.action) {
      case "list":
        // All folders' jobs, without the folder filter. The agents are listed by the CLI's --agents, not here.
        if (request.all === true) return yield* promise(Actions.jobs(context.client))
        return yield* projectJobs(context)
      case "start": {
        const policy = yield* context.policyFor(request.network)
        const spec = yield* chooseAgent(context, startSpec(request, { cwd: context.directory, policy, settings: context.settings, trusted: context.trusted }))
        const info = yield* promise(Actions.start(context.client, spec))
        context.started?.(info.id, info.last_seq)
        return info
      }
      case "send":
        return yield* promise(
          Actions.send(
            context.client,
            yield* ownJob(context, request.job),
            request.text,
            yield* context.policyFor(context.laterTurn?.network),
            request.mode,
            context.laterTurn?.widen,
          ),
        )
      case "answer":
        if (context.canAnswer === false) return yield* Effect.fail(new Error("answer needs a terminal: only the user answers a job's questions"))
        return yield* promise(
          Actions.answer(context.client, yield* ownJob(context, request.job), request.request, answerOf(request)),
        )
      case "stop":
        return yield* promise(Actions.stop(context.client, yield* ownJob(context, request.job)))
      case "resume":
        return yield* promise(
          Actions.resume(
            context.client,
            yield* ownJob(context, request.job),
            yield* context.policyFor(context.laterTurn?.network),
            request.text,
            context.laterTurn?.widen,
          ),
        )
      case "status":
        if (request.job === undefined) return yield* projectJobs(context)
        return yield* promise(Actions.status(context.client, yield* ownJob(context, request.job)))
      case "result":
        return yield* promise(Actions.result(context.client, yield* ownJob(context, request.job)))
      case "rename":
        return yield* promise(Actions.rename(context.client, yield* ownJob(context, request.job), request.title))
      case "wait": {
        const jobs = yield* Effect.all(request.jobs.map((job) => ownJob(context, job)))
        return yield* promise(Actions.wait(context.client, jobs, request.seconds, context.signal))
      }
      case "usage":
        return yield* promise(Actions.usage(context.client, request.agent, request.fresh))
      case "plan":
        return yield* promise(Actions.plan(context.client, planRequest(request, context.settings)))
      case "events":
        return yield* Effect.fail(new Error("events are streamed by the stdin mode, not returned"))
    }
  })
}

function promise<A>(value: Promise<A>): Effect.Effect<A, Error> {
  return Effect.tryPromise({ try: () => value, catch: (error) => (error instanceof Error ? error : new Error(String(error))) })
}

/** A job id is used only when the job belongs to this project. Otherwise the id is unknown here. */
function ownJob(context: RunContext, job: string): Effect.Effect<string, Error> {
  return promise(Actions.status(context.client, job)).pipe(
    Effect.flatMap((info) =>
      inProject(info, context.directory)
        ? Effect.succeed(job)
        : Effect.fail(new Error(`No job ${job} in this project.`)),
    ),
  )
}

function projectJobs(context: RunContext): Effect.Effect<JobInfo[], Error> {
  return promise(Actions.jobs(context.client, (job) => inProject(job, context.directory)))
}

function answerOf(request: Extract<Request, { action: "answer" }>): Answer {
  return {
    decision: request.decision,
    scope: request.scope,
    option: request.option ?? null,
    text: request.text ?? null,
  }
}

function planRequest(request: Extract<Request, { action: "plan" }>, settings: Settings): Partial<PlanRequest> {
  return {
    agent: request.agent,
    model: request.model ?? null,
    prompt: request.prompt ?? null,
    reserve: reserveOf(settings),
  }
}

function reserveOf(settings: Settings): NonNullable<PlanRequest["reserve"]> {
  const reserve = settings.reservePercent
  return { claude: reserve, codex: reserve, antigravity: reserve, opencode: reserve }
}

/**
 * A job with agent auto takes the agent of a plan made with the reserve of the settings. The backend
 * would plan without it, so the reserve has to be asked for here.
 */
function chooseAgent(context: RunContext, spec: JobSpec): Effect.Effect<JobSpec, Error> {
  if (spec.agent !== "auto") return Effect.succeed(spec)
  return promise(
    Actions.plan(context.client, { model: spec.model, prompt: spec.prompt, reserve: reserveOf(context.settings) }),
  ).pipe(
    Effect.map((plan) => ({
      ...spec,
      agent: plan.agent,
      model: spec.model ?? plan.model,
      effort: spec.effort ?? plan.effort,
    })),
  )
}
