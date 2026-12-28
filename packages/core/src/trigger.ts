// Unattended runs started by `POST /trigger`. Off unless the config enables them and a token of at least 32
// characters is set in the environment variable the config names. The inputs are plain values, so the rules
// can be tested without the server or the config schema.

import crypto from "node:crypto"
import path from "node:path"

import type { Entry } from "@yukioshi/schema/config"
import type { Rule } from "@yukioshi/schema/permission"
import * as Policy from "./permission/policy.js"

export type TriggerSettings = {
  readonly enabled?: boolean
  readonly token_env?: string
  readonly directories?: readonly string[]
  readonly mode?: "review" | "plan"
}

export type ResolvedTriggers =
  | {
      readonly enabled: true
      readonly token: string
      readonly directories: readonly string[]
      readonly mode: "review" | "plan"
    }
  | {
      readonly enabled: false
      readonly reason?: string
    }

const MIN_TOKEN_LENGTH = 32

export function constantTimeCompare(a: string, b: string): boolean {
  const hashA = crypto.createHash("sha256").update(a, "utf-8").digest()
  const hashB = crypto.createHash("sha256").update(b, "utf-8").digest()
  return crypto.timingSafeEqual(hashA, hashB)
}

export function resolveTriggers(
  settings: TriggerSettings | undefined,
  env: Readonly<Record<string, string | undefined>>,
): ResolvedTriggers {
  if (!settings?.enabled) return { enabled: false }
  const tokenEnv = settings.token_env?.trim()
  if (!tokenEnv) return { enabled: false, reason: "Triggers: refused to enable because 'token_env' is not set." }
  const token = env[tokenEnv]
  if (!token || token.trim().length === 0)
    return {
      enabled: false,
      reason: `Triggers: refused to enable because environment variable '${tokenEnv}' is unset.`,
    }
  if (token.length < MIN_TOKEN_LENGTH)
    return {
      enabled: false,
      reason: `Triggers: refused to enable because environment variable '${tokenEnv}' is shorter than ${MIN_TOKEN_LENGTH} characters.`,
    }
  return {
    enabled: true,
    token,
    directories: settings.directories ?? [],
    mode: settings.mode === "plan" ? "plan" : "review",
  }
}

// Returns the token from an `Authorization: Bearer <token>` header, or undefined when the header is not one.
export function bearerToken(header: string | undefined): string | undefined {
  if (!header?.startsWith("Bearer ")) return undefined
  const token = header.slice("Bearer ".length).trim()
  return token.length > 0 ? token : undefined
}

// A request directory containing `..` is refused before any file system lookup.
export function isPlainDirectory(directory: string): boolean {
  return directory.trim().length > 0 && !directory.includes("..")
}

// Both sides must already be resolved with fs.realpath, so a symlink cannot point outside the list.
export function isAllowedDirectory(realDirectory: string, realAllowed: readonly string[]): boolean {
  return realAllowed.includes(realDirectory)
}

// The settings the user wrote in the global config. A project config cannot enable triggers, so only documents in the
// global config folder are read, as the audit log does. The last one that sets `triggers` wins.
export function settings(entries: readonly Entry[], globalConfigDirectory: string): TriggerSettings | undefined {
  const root = path.resolve(globalConfigDirectory)
  return entries.reduce<TriggerSettings | undefined>((current, entry) => {
    if (entry.type !== "document" || entry.path === undefined) return current
    if (path.resolve(path.dirname(entry.path)) !== root) return current
    return entry.info.triggers ?? current
  }, undefined)
}

// Actions that only read. A run nobody watches may use them; everything else is asked (review) or denied (plan).
export const READ_ONLY = ["read", "grep", "glob", "list", "todoread", "todowrite"] as const

// The rules of a triggered session, kept on the session so that its subagents inherit them. The agent's own rules come
// first, so these last-match rules decide. A read-only action is allowed only when the agent allows it everywhere, and
// the agent's scoped rules are repeated after the grant, so a scoped ask or deny still applies (as in automation).
export function sessionRules(mode: "review" | "plan", agentRules: readonly Rule[]): Rule[] {
  const policy = Policy.fromRules(agentRules)
  const rules: Rule[] = [{ action: "*", resource: "*", effect: mode === "plan" ? "deny" : "ask" }]
  for (const action of READ_ONLY) {
    if (Policy.evaluate(policy, action, "*").effect !== "allow") continue
    rules.push({ action, resource: "*", effect: "allow" }, ...Policy.scopedRules(policy, action))
  }
  return rules
}
