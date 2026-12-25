import { Effect } from "effect"
import type { AgentsClient, Answer, JobInfo, JobSpec, PlanRequest, Policy } from "@yukioshi/agents"
import * as Actions from "./actions"
import { inProject, startSpec } from "./job"
import type { Request } from "./request"
import type { AgentsSettings } from "./settings"

export interface RunContext {
  readonly client: AgentsClient
  readonly directory: string
  readonly settings: AgentsSettings
  /** The policy of a new job. Computed by the program, never taken from a caller. */
  readonly policyFor: () => Effect.Effect<Policy, Error>
  /** Stops a wait when the caller goes away. */
  readonly signal?: AbortSignal
  /** Called after a job has started, for example to tell the user when it needs an answer. */
  readonly started?: (job: string, after: number) => void
}

/** Every request that the command, the stdin mode and the model tool can make. */
export function run(context: RunContext, request: Request): Effect.Effect<unknown, Error> {
  return Effect.gen(function* () {
    switch (request.action) {
      case "list":
        return yield* promise(Actions.list(context.client))
      case "start": {
        const policy = yield* context.policyFor()
        const spec = yield* chooseAgent(context, startSpec(request, { cwd: context.directory, policy, settings: context.settings }))
        const info = yield* promise(Actions.start(context.client, spec))
        context.started?.(info.id, info.last_seq)
        return info
      }
      case "send":
        return yield* promise(
          Actions.send(context.client, yield* ownJob(context, request.job), request.text, request.mode),
        )
      case "answer":
        return yield* promise(
          Actions.answer(context.client, yield* ownJob(context, request.job), request.request, answerOf(request)),
        )
      case "stop":
        return yield* promise(Actions.stop(context.client, yield* ownJob(context, request.job)))
      case "resume":
        return yield* promise(Actions.resume(context.client, yield* ownJob(context, request.job), request.text))
      case "status":
        if (request.job === undefined) return yield* projectJobs(context)
        return yield* promise(Actions.status(context.client, yield* ownJob(context, request.job)))
      case "result":
        return yield* promise(Actions.result(context.client, yield* ownJob(context, request.job)))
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
  return promise(Actions.jobs(context.client)).pipe(
    Effect.map((jobs) => jobs.filter((job) => inProject(job, context.directory))),
  )
}

function answerOf(request: Extract<Request, { action: "answer" }>): Answer {
  return {
    decision: request.decision,
    scope: request.scope,
    option: request.option ?? null,
    text: request.text ?? null,
  }
}

function planRequest(request: Extract<Request, { action: "plan" }>, settings: AgentsSettings): Partial<PlanRequest> {
  return {
    agent: request.agent,
    model: request.model ?? null,
    prompt: request.prompt ?? null,
    reserve: reserveOf(settings),
  }
}

function reserveOf(settings: AgentsSettings): NonNullable<PlanRequest["reserve"]> {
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
