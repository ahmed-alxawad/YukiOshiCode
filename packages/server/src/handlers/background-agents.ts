import { Service as BackgroundAgentsService } from "@yukioshi/core/background-agents/index"
import { jobSetup, type Rule } from "@yukioshi/core/background-agents/setup"
import { PermissionMode } from "@yukioshi/core/permission/mode"
import { Agent } from "@yukioshi/core/agent"
import { Session } from "@yukioshi/core/session"
import { ServiceUnavailableError } from "@yukioshi/protocol/errors"
import { Effect } from "effect"
import type { EmbeddedProgram } from "@yukioshi/agents"
import { backendWireOf } from "@yukioshi/core/background-agents/backend"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"
import { response } from "../location"

// The TUI's setup for a job and the backend settings. The settings are the user's own; the backend's secret is never
// read here.

/** The settings route's answer: the user's settings, the backend fields from backendWireOf, and the program. */
export function settingsWire(
  settings: Settings,
  service: { readonly available: boolean; readonly program?: string; readonly embedded: EmbeddedProgram | null },
) {
  return {
    enabled: settings.enabled,
    available: service.available,
    reservePercent: settings.reservePercent,
    ...backendWireOf(settings),
    network: settings.network,
    program: service.program ?? null,
    embedded: service.embedded,
  }
}
export const BackgroundAgentsHandler = HttpApiBuilder.group(Api, "server.backgroundAgents", (handlers) =>
  Effect.gen(function* () {
    const unavailable = (message: string) => new ServiceUnavailableError({ message, service: "opencode" })
    // Read once when the group is built, as the session handlers do: a per-request requirement would reach every route.
    const sessions = yield* Session.Service
    return handlers
      .handle(
        "backgroundAgents.setup",
        Effect.fn("server.backgroundAgents.setup")(function* ({ query }) {
          const service = yield* BackgroundAgentsService
          const agents = yield* Agent.Service
          return yield* response(
            Effect.gen(function* () {
              const settings = yield* service.settings.pipe(Effect.mapError((error) => unavailable(error.message)))
              const mode = yield* PermissionMode.resolve(
                (id) => sessions.get(id).pipe(Effect.orElseSucceed(() => undefined)),
                (query.sessionID ?? "") as never,
              )
              const info = query.agent === undefined ? undefined : yield* agents.get(query.agent as never)
              const rules: readonly Rule[] = (info?.permissions ?? []).map((rule) => ({
                action: rule.action,
                resource: rule.resource,
                effect: rule.effect,
              }))
              const trusted = yield* Effect.promise(() => service.isTrusted())
              return jobSetup({ settings, available: service.available, trusted, mode, rules })
            }),
          )
        }),
      )
      .handle(
        "backgroundAgents.settings",
        Effect.fn("server.backgroundAgents.settings")(function* () {
          const service = yield* BackgroundAgentsService
          return yield* response(
            service.settings.pipe(
              Effect.mapError((error) => unavailable(error.message)),
              Effect.map((settings: Settings) => settingsWire(settings, service)),
            ),
          )
        }),
      )
  }),
)
