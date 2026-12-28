import type { SettingsNotice } from "@yukioshi/agents"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Global } from "@yukioshi/util/global"
import { Effect, Layer } from "effect"
import { Bus } from "../bus.js"
import { Config } from "../config.js"
import { ConfigUntrusted } from "../config/untrusted.js"
import { Location } from "../location.js"
import { ProjectTrust } from "../project/trust.js"
import { Project } from "@yukioshi/schema/project"
import { Service, type BackgroundAgentsError, type Settings } from "./interface.js"
import { backendOptionsOf, openBackend, openRunningBackend, Program, programAvailable, type BackendOptions } from "./backend.js"
import { JobChanged, followBackend, type Follow } from "./events.js"
import * as listeners from "./listeners.js"
import { inProject } from "./job.js"
import { make } from "./service.js"
import { readPause } from "./pause.js"
import { settingsOf } from "./settings-source.js"
import { isWarningNotice, settingsNoticeText } from "./settings-notice.js"

const isBackgroundError = (error: unknown): error is BackgroundAgentsError =>
  typeof error === "object" && error !== null && (error as { _tag?: unknown })._tag === "BackgroundAgentsError"

/**
 * The service for one location. Settings come from the `background_agents` key of the config. Without a backend program
 * (none set, or none embedded) the service still builds: every call fails with "not available", so the app starts.
 *
 * The backend is started on the first call that needs it. Jobs are followed only while a listener of the job events
 * is present: they are picked up again when one comes, from the backend's own list, and they stop when the last one
 * leaves or the app closes.
 */
export const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const location = yield* Location.Service
    const global = yield* Global.Service
    const bus = yield* Bus.Service
    const program = yield* Program
    const scope = yield* Effect.scope
    const settings: Effect.Effect<Settings, BackgroundAgentsError> = Effect.gen(function* () {
      const entries = yield* config.entries()
      const parsed = settingsOf(entries)
      if (!parsed.ok) return yield* Effect.fail({ _tag: "BackgroundAgentsError" as const, message: parsed.message })
      return parsed.value
    }).pipe(Effect.mapError((error) => (isBackgroundError(error) ? error : { _tag: "BackgroundAgentsError" as const, message: String(error) })))
    const trustRoot = ConfigUntrusted.trustRoot(
      location.directory,
      location.project.id === Project.ID.global ? undefined : location.project.directory,
    )
    // Read at each use, not once here: a server started before `yukioshi trust` must see the grant.
    const isTrusted = () =>
      ProjectTrust.canonical(trustRoot)
        .then((canonical) => ProjectTrust.status(canonical, global.state))
        .then((status) => status === "trusted", () => false)
    const available = programAvailable(program)
    const unavailable = () => Promise.reject(new Error("The agent backend is not available in this build."))
    // What a connection reports about a change of the backend's settings goes to the log: this service has no screen.
    const reportSettings = (notices: readonly SettingsNotice[]) => {
      for (const notice of notices) {
        const log = isWarningNotice(notice) ? Effect.logWarning : Effect.logInfo
        Effect.runFork(log(settingsNoticeText(notice)))
      }
    }
    // The backend's own settings come from `background_agents` at each connection, so a change applies at the next one.
    const backendOptions = settings.pipe(Effect.map((current): BackendOptions => ({ ...backendOptionsOf(current), onSettings: reportSettings })))

    // One follower per location, while a listener of the job events is present: it follows the backend's events of the
    // folder, so jobs started by the TUI or the cli are reported too. It ends when the last listener leaves.
    let following: AbortController | undefined
    let watching = false
    // A backend that is not running yet, or that closed the connection, is asked again after a while.
    // Each reconnect reads the user's settings as they are now: a settings change, or a stricter one, must not be undone
    // by the settings of the first connection.
    const loop = (signal: AbortSignal) =>
      Effect.gen(function* () {
        const follow: Follow = {
          open: async (connection) => {
            if (program === undefined) return unavailable()
            return openRunningBackend(program, connection, await Effect.runPromise(backendOptions))
          },
          inFolder: (info) => inProject(info, location.directory),
          publish: (kind, info, result, notice) =>
            bus.publish(JobChanged, { kind, job: info.id, info, result, notice }).pipe(Effect.ignore),
        }
        while (!signal.aborted) {
          yield* followBackend(follow, signal)
          if (signal.aborted) return
          yield* Effect.sleep("2 seconds")
        }
      })
    // Reads the backend's settings here, in the effect: a connection opened later reads nothing from the runtime.
    const startFollowing = () =>
      Effect.suspend(() => {
        if (!watching || following !== undefined || program === undefined) return Effect.void
        return Effect.gen(function* () {
          // With the feature off nothing follows: no connection, no retry, no events from the backend.
          const current = yield* settings
          if (!current.enabled) return
          if (!watching || following !== undefined) return
          const controller = new AbortController()
          following = controller
          yield* Effect.forkIn(
            loop(controller.signal).pipe(
              Effect.ensuring(
                Effect.sync(() => {
                  if (following === controller) following = undefined
                }),
              ),
              Effect.onInterrupt(() => Effect.sync(() => controller.abort())),
            ),
            scope,
          )
        })
      })
    const stopFollowing = () => {
      following?.abort()
      following = undefined
    }

    const setWatching = (on: boolean) => {
      if (on === watching) return
      watching = on
      if (on) Effect.runFork(startFollowing().pipe(Effect.ignore))
      else stopFollowing()
    }
    const unsubscribe = listeners.onChange((count) => setWatching(count > 0))
    yield* Effect.addFinalizer(() =>
      Effect.sync(() => {
        unsubscribe()
        watching = false
        stopFollowing()
      }),
    )
    if (listeners.listeners() > 0) setWatching(true)

    return make({
      settings,
      available,
      program: program?.explicit,
      embedded: program?.embedded ?? null,
      directory: location.directory,
      trusted: isTrusted,
      pause: () => readPause(Global.Path.data),
      open: async (signal) => {
        if (program === undefined) return unavailable()
        return openBackend(program, signal, await Effect.runPromise(backendOptions))
      },
      // A job started through the server: the follower is running when someone listens.
      follow: () => startFollowing().pipe(Effect.ignore),
    })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Location.node, Config.node, Global.node, Bus.node],
})
