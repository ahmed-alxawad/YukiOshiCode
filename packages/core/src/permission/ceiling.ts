export * as PermissionCeiling from "./ceiling.js"

import { Effect } from "effect"
import type { Agent } from "../agent.js"
import type { SessionSchema } from "../session/schema.js"
import type { SessionStore } from "../session/store.js"
import { PermissionMode } from "./mode.js"
import { PermissionPolicy } from "./policy.js"

/** The modes that answer without changing the project. A subagent of one may do nothing that mode may not. */
const RESTRICTED: Readonly<Record<string, string>> = { plan: "Plan", reasoning: "Reasoning", research: "Research" }

/** Marks the request of a shell command of a restricted mode that no OS sandbox confines: a person answers it. */
export const UNCONFINED_SHELL = "read_only_unsandboxed"
export const UNCONFINED_NOTICE =
  "Plan, Reasoning and Research mode ask before every shell command that runs without an OS sandbox, because it could sign in to the local server. Turn on the sandbox or use Build mode."

/** The restricted agents one session runs, and its parent. */
const inspect = Effect.fnUntraced(function* (
  sessions: SessionStore.Interface,
  agents: Agent.Interface,
  sessionID: SessionSchema.ID,
) {
  const session = yield* sessions.get(sessionID)
  if (!session) return
  const reply = (yield* sessions
    .messages({ sessionID, type: "assistant", order: "desc", limit: 1 })
    .pipe(Effect.orDie))[0]
  const found: Agent.Info[] = []
  // No agent selected means the default one, but a missing reply names no agent at all.
  for (const id of [session.agent, ...(reply?.type === "assistant" ? [reply.agent] : [])]) {
    const agent = yield* agents.resolve(id)
    if (agent && RESTRICTED[agent.id]) found.push(agent)
  }
  return { parentID: session.parentID, found }
})

/**
 * The name of the mode that keeps a session read-only, its own or one above it: a restricted agent mode or the plan
 * permission mode.
 */
export const restriction = Effect.fnUntraced(function* (
  sessions: SessionStore.Interface,
  agents: Agent.Interface,
  sessionID: SessionSchema.ID,
) {
  const seen = new Set<SessionSchema.ID>()
  let current: SessionSchema.ID | undefined = sessionID
  while (current && !seen.has(current)) {
    seen.add(current)
    const session: Effect.Success<ReturnType<typeof inspect>> = yield* inspect(sessions, agents, current)
    if (!session) break
    const agent = session.found[0]
    if (agent) return RESTRICTED[agent.id]
    current = session.parentID
  }
  if ((yield* PermissionMode.resolve(sessions.get, sessionID)) === "plan") return RESTRICTED.plan
  return undefined
})

/**
 * Why a session may not start, prompt or steer `target`, or work that has no session yet. A read-only session reaches
 * only itself and its own subagents, which carry its ceiling; anything else would do what it may not.
 */
export const outside = Effect.fnUntraced(function* (
  sessions: SessionStore.Interface,
  agents: Agent.Interface,
  sessionID: SessionSchema.ID,
  target?: SessionSchema.ID,
) {
  const mode = yield* restriction(sessions, agents, sessionID)
  if (!mode) return undefined
  const seen = new Set<SessionSchema.ID>()
  let current = target
  while (current && !seen.has(current)) {
    if (current === sessionID) return undefined
    seen.add(current)
    current = (yield* sessions.get(current))?.parentID
  }
  return `${mode} mode refused: this session may not start or steer work outside itself. Ask the user to leave ${mode} mode.`
})

/**
 * The rules of the restricted modes above a session, one policy per mode, so that the subagent's own agent can only
 * narrow them. Read from the stored sessions on every request: it holds for every way a subagent is started or
 * resumed, and leaving the mode in the parent frees it.
 *
 * A session runs the mode of its latest reply, which in auto mode differs from the selected agent. Both count, so a
 * switch into a restricted mode holds at once, and a switch out of it from the first reply in the new mode.
 */
export const resolve = Effect.fnUntraced(function* (
  sessions: SessionStore.Interface,
  agents: Agent.Interface,
  sessionID: SessionSchema.ID,
) {
  const seen = new Set<SessionSchema.ID>([sessionID])
  const found = new Map<string, Agent.Info>()
  let current = (yield* sessions.get(sessionID))?.parentID
  while (current && !seen.has(current)) {
    seen.add(current)
    const session: Effect.Success<ReturnType<typeof inspect>> = yield* inspect(sessions, agents, current)
    if (!session) break
    for (const agent of session.found) found.set(agent.id, agent)
    current = session.parentID
  }
  return Array.from(found.values(), (agent) => ({
    policy: PermissionPolicy.fromRules(agent.permissions),
    message: `${RESTRICTED[agent.id]} mode refused this tool call: a subagent may do nothing that ${RESTRICTED[agent.id]} mode may not. Stay read-only, or ask the user to leave ${RESTRICTED[agent.id]} mode.`,
  }))
})
