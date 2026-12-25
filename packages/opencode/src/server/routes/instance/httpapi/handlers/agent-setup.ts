import { Effect } from "effect"
import { HttpApiBuilder } from "effect/unstable/httpapi"
import { Agent } from "@/agent/agent"
import { Config } from "@/config/config"
import { policyFor, type RuleInput } from "@/agents/policy"
import { parseSettings, type AgentsSettings } from "@/agents/settings"
import { Permission, type Mode } from "@/permission"
import { Session } from "@/session/session"
import { InstanceHttpApi } from "../api"
import { InvalidRequestError } from "../errors"
import type { AgentSetup, AgentSetupQuery } from "../groups/agent-setup"

// Without a session there are no session rules and no session mode, so the default applies.
const NO_SESSION_MODE: Mode = "manual"

/** The setup that a job started with these rules and this mode gets. The program decides it, never the caller. */
export function setupOf(settings: AgentsSettings, rules: readonly RuleInput[], mode: Mode): AgentSetup {
  return {
    enabled: settings.enabled,
    reservePercent: settings.reservePercent,
    limits: {
      minutes: settings.limits.minutes,
      turns: settings.limits.turns,
      costUsd: settings.limits.costUsd,
    },
    policy: policyFor(rules, mode),
  }
}

export const agentSetupHandlers = HttpApiBuilder.group(InstanceHttpApi, "agentSetup", (handlers) =>
  Effect.gen(function* () {
    const agents = yield* Agent.Service
    const config = yield* Config.Service
    const sessions = yield* Session.Service
    const permission = yield* Permission.Service

    const setup = Effect.fn("AgentSetupHttpApi.setup")(function* (ctx: { query: typeof AgentSetupQuery.Type }) {
      const parsed = parseSettings((yield* config.get()).agents)
      if (!parsed.ok) return yield* Effect.fail(new InvalidRequestError({ message: parsed.message, field: "agents" }))

      const info = yield* agents.get(ctx.query.agent)
      const sessionID = ctx.query.sessionID
      if (sessionID === undefined) {
        return setupOf(parsed.value, Permission.merge(info.permission), NO_SESSION_MODE)
      }
      const session = yield* sessions
        .get(sessionID)
        .pipe(
          Effect.mapError(
            () => new InvalidRequestError({ message: "The session of this request is gone.", field: "sessionID" }),
          ),
        )
      const rules = Permission.merge(info.permission, session.permission ?? [])
      return setupOf(parsed.value, rules, yield* permission.getMode(sessionID))
    })

    return handlers.handle("setup", setup)
  }),
)
