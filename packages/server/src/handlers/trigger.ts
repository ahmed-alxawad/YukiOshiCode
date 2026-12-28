// POST /trigger: starts an unattended run in one of the directories the global config lists, with a bearer token from
// the environment. Nobody watches such a run, so its session gets rules that let only reads run (see
// Trigger.sessionRules), and any ask that still reaches the run is refused at once.

import { Agent } from "@yukioshi/core/agent"
import { Audit } from "@yukioshi/core/audit/index"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { Location } from "@yukioshi/core/location"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { Permission } from "@yukioshi/core/permission"
import { Plugin } from "@yukioshi/core/plugin"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import * as Trigger from "@yukioshi/core/trigger"
import { Model } from "@yukioshi/schema/model"
import { Provider } from "@yukioshi/schema/provider"
import { Global } from "@yukioshi/util/global"
import { ByteSize, Cause, Deferred, Effect, Layer, Option, Result } from "effect"
import { HttpIncomingMessage, HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http"
import fs from "node:fs/promises"
import path from "node:path"

const MAX_BODY_BYTES = 65_536
const CONTROL_CHARACTERS = /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/
const ALLOWED_FIELDS = new Set(["prompt", "directory", "model"])
const REFUSED_START = "could not start the run safely"

// Directories with a run in progress. A second request for one of them gets 409 until the first run has ended.
const activeDirectories = new Set<string>()

export function clearActiveDirectoriesForTest(): void {
  activeDirectories.clear()
}

const json = (body: unknown, status: number) => HttpServerResponse.jsonUnsafe(body, { status })

type RunInput = {
  readonly prompt: string
  readonly model?: string
  readonly directory: string
  readonly mode: "review" | "plan"
  readonly auditOn: boolean
  readonly stateDirectory: string
}

export const layer = Layer.unwrap(
  Effect.gen(function* () {
    const global = yield* Global.Service
    const locations = yield* LocationServiceMap.Service

    // The global config is read through its own location, so no project is loaded before the checks below. It is read
    // per request: at startup it would boot a location in every server, whether triggers are used or not.
    const readGlobal = Config.Service.use((config) => config.entries()).pipe(
      Effect.provide(locations.get(Location.Ref.make({ directory: AbsolutePath.make(global.config) }))),
      Effect.orDie,
    )

    // One run: create its session with the rules, check the stored session, send the prompt, and wait for the end.
    // It runs inside the directory's own location, so its session and permission services are that directory's.
    const run = (input: RunInput, admitted: Deferred.Deferred<string | undefined>) =>
      Effect.gen(function* () {
        const sessions = yield* Session.Service
        const agents = yield* Agent.Service
        const bus = yield* Bus.Service
        const permission = yield* Permission.Service

        // The agents come from plugins, which a location that was just opened is still loading.
        yield* Plugin.awaitActivation
        const agentID = input.mode === "plan" ? "plan" : "build"
        const agent = yield* agents.get(Agent.ID.make(agentID))
        if (!agent) return
        const rules = Trigger.sessionRules(input.mode, agent.permissions)
        const model = input.model === undefined ? undefined : pickModel(input.model)
        const created = yield* sessions.create({
          title: `Trigger: ${input.prompt.slice(0, 50)}`,
          agent: Agent.ID.make(agentID),
          model: model && { id: Model.ID.make(model.id), providerID: Provider.ID.make(model.providerID) },
          permissions: rules,
          location: { directory: AbsolutePath.make(input.directory) },
        })
        const sessionID = created.id
        yield* sessions.setPermissionMode({ sessionID, mode: input.mode })
        const stored = yield* sessions.get(sessionID)
        // Nothing is sent unless the session holds the agent, the rules and the mode of this run.
        if (
          stored.agent !== agentID ||
          stored.permissionMode !== input.mode ||
          JSON.stringify(stored.permissions ?? []) !== JSON.stringify(rules)
        )
          return

        if (input.auditOn) {
          yield* Effect.promise(() =>
            Audit.writeEntry(Audit.root(input.stateDirectory), {
              event: "trigger",
              directory: input.directory,
              session: sessionID,
              prompt: input.prompt,
              mode: input.mode,
              ...(input.model ? { model: input.model } : {}),
            }).catch(() => undefined),
          )
        }

        // True when the session is the run's own or a subagent of it. Asks from those are refused as they come.
        const within = (asker: string): Effect.Effect<boolean> =>
          Effect.gen(function* () {
            let current: string | undefined = asker
            for (let depth = 0; current !== undefined && depth < 16; depth++) {
              if (current === sessionID) return true
              const info: Option.Option<{ readonly parentID?: string }> = yield* sessions
                .get(current as typeof sessionID)
                .pipe(Effect.option)
              if (Option.isNone(info)) return false
              current = info.value.parentID
            }
            return false
          })
        const unsubscribe = yield* bus.listen((event) => {
          if (event.type !== Permission.Event.Asked.type) return Effect.void
          const request = event.data as Permission.Request
          return within(request.sessionID).pipe(
            Effect.flatMap((mine) =>
              mine ? permission.reply({ requestID: request.id, reply: "reject" }).pipe(Effect.ignore) : Effect.void,
            ),
          )
        })

        // Asks are settled as refused while the prompt is admitted; the listener above covers any later ask.
        const prompted = yield* sessions
          .prompt({ sessionID, text: input.prompt })
          .pipe(Effect.provideService(Permission.Unattended, []), Effect.result)
        if (Result.isFailure(prompted)) {
          yield* unsubscribe
          return
        }
        yield* Deferred.succeed(admitted, sessionID)
        yield* sessions.wait(sessionID).pipe(Effect.ensuring(unsubscribe))
      })

    const handle: (
      request: HttpServerRequest.HttpServerRequest,
      // The run's agent and permission services come from the directory's location, not from the request.
    ) => Effect.Effect<HttpServerResponse.HttpServerResponse, never, Session.Service | Bus.Service> = Effect.fn("Trigger.handle")(function* (request: HttpServerRequest.HttpServerRequest) {
      const entries = yield* readGlobal
      const resolved = Trigger.resolveTriggers(Trigger.settings(entries, global.config), process.env)
      if (!resolved.enabled) {
        if (resolved.reason) yield* Effect.logWarning(resolved.reason)
        return json({ error: "Not Found" }, 404)
      }

      const token = Trigger.bearerToken(request.headers.authorization)
      if (token === undefined || !Trigger.constantTimeCompare(token, resolved.token)) {
        return json({ error: "Unauthorized" }, 401)
      }

      const contentType = request.headers["content-type"]
      if (!contentType || !contentType.toLowerCase().startsWith("application/json")) {
        return json({ error: "Unsupported Media Type: Content-Type must be application/json" }, 415)
      }
      const declared = request.headers["content-length"]
      if (declared !== undefined && Number.isFinite(Number(declared)) && Number(declared) > MAX_BODY_BYTES) {
        return json({ error: "Payload too large: body must not exceed 64 KB" }, 413)
      }

      // A body sent without a length is cut off while it is read, so it is never held whole.
      const rawBody = yield* request.text.pipe(
        Effect.provideService(HttpIncomingMessage.MaxBodySize, ByteSize.bytes(MAX_BODY_BYTES)),
        Effect.orElseSucceed(() => undefined),
      )
      if (rawBody === undefined || Buffer.byteLength(rawBody, "utf-8") > MAX_BODY_BYTES) {
        return json({ error: "Payload too large: body must not exceed 64 KB" }, 413)
      }

      let parsed: unknown
      try {
        parsed = JSON.parse(rawBody)
      } catch {
        return json({ error: "Invalid JSON" }, 400)
      }
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        return json({ error: "Body must be a JSON object" }, 400)
      }
      const body = parsed as Record<string, unknown>
      for (const key of Object.keys(body)) {
        if (!ALLOWED_FIELDS.has(key)) return json({ error: `Unknown field: '${key}'` }, 400)
      }
      if (typeof body.prompt !== "string" || body.prompt.trim().length === 0) {
        return json({ error: "Field 'prompt' must be a non-empty string" }, 400)
      }
      if (CONTROL_CHARACTERS.test(body.prompt)) {
        return json({ error: "Field 'prompt' must not contain control characters" }, 400)
      }
      if (body.model !== undefined && (typeof body.model !== "string" || body.model.trim().length === 0)) {
        return json({ error: "Field 'model' must be a string in provider/model format" }, 400)
      }
      if (typeof body.directory !== "string" || body.directory.trim().length === 0) {
        return json({ error: "Field 'directory' must be a non-empty string" }, 400)
      }
      if (!Trigger.isPlainDirectory(body.directory)) {
        return json({ error: "Forbidden: directory path must not contain '..'" }, 403)
      }

      const resolvedDirectory = path.resolve(body.directory)
      const realDirectory = yield* Effect.promise(() => fs.realpath(resolvedDirectory).catch(() => resolvedDirectory))
      const realAllowed = yield* Effect.promise(() =>
        Promise.all(resolved.directories.map((item) => fs.realpath(path.resolve(item)).catch(() => path.resolve(item)))),
      )
      if (!Trigger.isAllowedDirectory(realDirectory, realAllowed)) {
        return json({ error: "Forbidden: directory not allowed" }, 403)
      }
      if (activeDirectories.has(realDirectory)) {
        return json({ error: "Conflict: a run is already active in this directory" }, 409)
      }

      // The lock is held until the run has ended, or until the start is refused.
      activeDirectories.add(realDirectory)
      const admitted = yield* Deferred.make<string | undefined>()
      const release = Effect.sync(() => activeDirectories.delete(realDirectory))
      const runInDirectory = run(
        {
          prompt: body.prompt,
          model: body.model as string | undefined,
          directory: realDirectory,
          mode: resolved.mode,
          auditOn: Audit.enabled(entries, global.config),
          stateDirectory: global.state,
        },
        admitted,
      ).pipe(
        Effect.catchCause((cause) => Effect.logError("trigger run failed", { cause: Cause.pretty(cause) })),
        Effect.ensuring(Deferred.succeed(admitted, undefined).pipe(Effect.andThen(release))),
        Effect.provide(locations.get(Location.Ref.make({ directory: AbsolutePath.make(realDirectory) }))),
      )
      yield* Effect.forkDetach(runInDirectory)

      const sessionID = yield* Deferred.await(admitted)
      if (sessionID === undefined) return json({ error: REFUSED_START }, 500)
      return json({ sessionID }, 202)
    })

    return HttpRouter.add("POST", "/trigger", (request) =>
      handle(request).pipe(
        Effect.catchCause((cause) =>
          Effect.logError("trigger endpoint error", { cause: Cause.pretty(cause) }).pipe(
            Effect.as(json({ error: "Internal error" }, 500)),
          ),
        ),
      ),
    )
  }),
)

function pickModel(value: string) {
  const [providerID, ...rest] = value.split("/")
  return { providerID, id: rest.join("/") }
}
