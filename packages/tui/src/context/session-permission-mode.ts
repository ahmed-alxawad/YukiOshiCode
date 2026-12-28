import type { PermissionMode } from "./permission"

/** The modes the session stores; `review` is for unattended runs and is not part of the cycle. */
export type SessionPermissionMode = "manual" | "auto" | "auto-all" | "plan" | "review"

const CYCLE: readonly SessionPermissionMode[] = ["manual", "auto", "auto-all", "plan"]

export function nextPermissionMode(mode: SessionPermissionMode) {
  return CYCLE[(CYCLE.indexOf(mode) + 1) % CYCLE.length]!
}

/**
 * What this interface does with a permission request: it answers by itself only when the session's mode is `auto-all`,
 * or when no mode was chosen and accepting is configured.
 */
export function clientPermissionMode(
  mode: SessionPermissionMode | undefined,
  configured: PermissionMode,
): PermissionMode {
  if (mode === undefined) return configured
  return mode === "auto-all" ? "autoaccept" : "prompt"
}
