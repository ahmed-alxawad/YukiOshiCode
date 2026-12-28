// Settings files can hold keys (provider API keys, MCP env and headers, service env). A backup masks what
// Redact recognises and leaves out any value under a secret-looking key, so no secret reaches the archive.
// The same key names decide what an import keeps from the local file when it replaces a settings file.
import { Redact } from "@yukioshi/core/redact"

export const PLACEHOLDER_PREFIX = "[REDACTED:"

// "token" but not "tokens": maxTokens and the like are limits, not secrets.
export const SECRET_NAME =
  /password|passwd|secret|token(?!s)|api[_-]?key|apikey|credential|private[_-]?key|access[_-]?key|authorization|^env$|^environment$/i

// The only settings an import writes without asking: they cannot start a program, loosen a protection or send data
// anywhere else. Every other key is asked about on its own, so a key added later is asked about too.
export const HARMLESS_KEYS = new Set(["$schema", "theme", "keybinds", "model", "small_model", "username", "default_agent"])

// A secret kept from the local file must not follow to another address.
const ADDRESS_KEYS = ["baseURL", "baseUrl", "url", "api", "endpoint", "host"]

export const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)

export interface Scrubbed {
  value: unknown
  left: number
  masked: number
}

// Masks known secret patterns first, then drops every secret-named key and every placeholder left behind.
export function scrub(value: unknown): Scrubbed {
  const counts = { left: 0, masked: 0 }
  const walk = (node: unknown): unknown => {
    if (typeof node === "string") {
      const masked = Redact.mask(node)
      if (masked !== node) counts.masked++
      return masked
    }
    if (Array.isArray(node)) return node.map(walk)
    if (!isObject(node)) return node
    const out: Record<string, unknown> = {}
    for (const [key, child] of Object.entries(node)) {
      if (SECRET_NAME.test(key)) {
        counts.left++
        continue
      }
      // Header values are masked whatever their name, except the plain headers (content-type, accept, user-agent).
      if (key.toLowerCase() === "headers" && isObject(child)) {
        out[key] = Object.fromEntries(
          Object.entries(child).map(([name, entry]) => {
            if (typeof entry !== "string" || Redact.isPlainHeader(name)) return [name, walk(entry)]
            if (entry !== "") counts.masked++
            return [name, entry === "" ? entry : `${PLACEHOLDER_PREFIX}header]`]
          }),
        )
        continue
      }
      out[key] = walk(child)
    }
    return out
  }
  return { value: walk(value), ...counts }
}

// Rebuilds the value an import will write: masked placeholders and missing secret keys take the local value.
export function restoreSecrets(current: unknown, next: unknown): unknown {
  if (typeof next === "string" && next.startsWith(PLACEHOLDER_PREFIX)) return current
  if (Array.isArray(next)) {
    const list = Array.isArray(current) ? current : []
    return next.map((value, index) => restoreSecrets(list[index], value)).filter((value) => value !== undefined)
  }
  if (!isObject(next)) return next
  // Placeholders are removed even when there is no local value, so they never reach the file.
  const moved = isObject(current) && ADDRESS_KEYS.some((key) => key in next && next[key] !== current[key])
  const base = isObject(current) && !moved ? current : {}
  const out: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(next)) {
    const restored = restoreSecrets(base[key], value)
    if (restored !== undefined) out[key] = restored
  }
  for (const [key, value] of Object.entries(base)) {
    if (!(key in next) && SECRET_NAME.test(key)) out[key] = value
  }
  return out
}

// Names of the top-level keys that need the user's own confirmation before they are written.
export function sensitiveTopKeys(value: Record<string, unknown>): string[] {
  return Object.keys(value).filter((key) => !HARMLESS_KEYS.has(key))
}
