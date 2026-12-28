import { Effect, Layer, Stream } from "effect"
import type { AgentsClient, Event } from "@yukioshi/agents"
import type { JobInfo, Policy } from "@yukioshi/agents/types"
import type { EmbeddedProgram } from "@yukioshi/agents"
import { Service, type BackgroundAgentsError, type BackgroundAgentsEvent, type Interface, type Settings } from "./interface.js"
import { run } from "./run.js"
import { NOT_PAUSED, type PauseState } from "./pause.js"
import { narrowerOf } from "./settings.js"
import type { Request, StartRequest } from "./request.js"

/** What the service needs from its program. Core does not pick the backend, the folder or the trust itself. */
export interface Deps {
  readonly settings: Effect.Effect<Settings, BackgroundAgentsError>
  /** Whether a backend program can run in this build. */
  readonly available: boolean
  /** The backend program named explicitly, if any. */
  readonly program?: string
  /** The copy of the backend this build embeds, if any. */
  readonly embedded?: EmbeddedProgram | null
  /** The folder of the session: `list` and `status` without a job are limited to it. */
  readonly directory: string
  /**
   * Whether the project is trusted: its jobs get the job tools by default only then. A function is read at each use, so a
   * trust granted or revoked while the service runs counts at once; a boolean is fixed at the start.
   */
  readonly trusted: boolean | (() => Promise<boolean>)
  /** The user's pause, read at each call. Missing means not paused (tests and builds without the file). */
  readonly pause?: () => Promise<PauseState>
  /** Connects to the backend. The program supplies it, so the embedded copy of the backend is its own choice. */
  readonly open: (signal?: AbortSignal) => Promise<AgentsClient>
  /** Starts following a job from its last event, in the background. Called after a job starts or resumes. */
  readonly follow: (job: string, after: number) => Effect.Effect<void>
}

const fail = (error: unknown): BackgroundAgentsError => ({
  _tag: "BackgroundAgentsError",
  message: error instanceof Error ? error.message : String(error),
})

/**
 * The service over the backend: each call checks the settings, opens the client and runs one request. The policy is
 * passed by the caller, who computed it from the session's mode and rules: this service never widens it.
 */
export function make(deps: Deps): Interface {
  const trustOf = deps.trusted
  const isTrusted = async (): Promise<boolean> => (typeof trustOf === "function" ? trustOf() : trustOf)
  const exec = <A = unknown>(request: Request, policy: Policy): Effect.Effect<A, BackgroundAgentsError> =>
    Effect.gen(function* () {
      const settings = yield* deps.settings
      const client = yield* Effect.tryPromise({ try: () => deps.open(), catch: fail })
      const trusted = yield* Effect.promise(isTrusted)
      const pause = yield* Effect.promise(() => (deps.pause ? deps.pause() : Promise.resolve(NOT_PAUSED)))
      const result = yield* run(
        {
          client,
          directory: deps.directory,
          settings,
          trusted,
          pause,
          // The caller's policy is the most this service gives: a level it names can only narrow it.
          policyFor: (network) =>
            Effect.succeed(network === undefined ? policy : { ...policy, network: narrowerOf(network, policy.network ?? "service") }),
        },
        request,
      ).pipe(Effect.mapError(fail))
      return result as A
    })
  return {
    settings: deps.settings,
    available: deps.available,
    program: deps.program,
    embedded: deps.embedded ?? null,
    isTrusted,
    start: (request: StartRequest, policy) =>
      exec<JobInfo>({ action: "start", ...request }, policy).pipe(
        Effect.tap((info) => deps.follow(info.id, info.last_seq ?? 0)),
      ),
    send: (job, text, mode, policy) => exec({ action: "send", job, text, mode }, policy),
    answer: (job, request, decision) =>
      exec(
        {
          action: "answer",
          job,
          request,
          decision: decision.decision,
          scope: decision.scope,
          option: decision.option ?? undefined,
          text: decision.text ?? undefined,
        },
        // Answers settle a request the job already has: they carry no new rights, so no policy is sent with them.
        emptyPolicy,
      ),
    stop: (job) => exec({ action: "stop", job }, emptyPolicy),
    // A resumed job gets the policy the caller computed now (the session's current mode), never a stored looser one.
    resume: (job, policy, text) =>
      exec<JobInfo>({ action: "resume", job, text }, policy).pipe(
        Effect.tap((info) => deps.follow(info.id, info.last_seq ?? 0)),
      ),
    status: (job) => exec({ action: "status", job }, emptyPolicy),
    list: (options) => exec({ action: "list", all: options?.all }, emptyPolicy),
    result: (job) => exec({ action: "result", job }, emptyPolicy),
    wait: (jobs, seconds) => exec({ action: "wait", jobs: [...jobs], seconds }, emptyPolicy),
    usage: (agent, fresh) => exec({ action: "usage", agent, fresh }, emptyPolicy),
    plan: (request) =>
      exec({ action: "plan", agent: request.agent, model: request.model ?? undefined, prompt: request.prompt ?? undefined }, emptyPolicy),
    events: (job) =>
      Stream.fromEffect(Effect.tryPromise({ try: () => deps.open(), catch: fail })).pipe(
        Stream.flatMap((client) =>
          Stream.fromAsyncIterable(client.events({ after: 0, jobs: job ? [job] : undefined }), fail),
        ),
        Stream.map((event: Event): BackgroundAgentsEvent => ({ type: "job.event", job: job ?? "", event })),
      ),
  }
}

/** For calls that start no work: the backend gets an empty policy, which allows nothing new. */
const emptyPolicy: Policy = { access: "read_only", rules: [] }

export const layer = (deps: Deps) => Layer.succeed(Service, make(deps))
