// API-key rotation for providers that expose several keys through options.apiKeys.
// The provider SDK keeps the first key in its settings, so requests replace that
// exact key in auth headers and query parameters at the fetch boundary.

const ROTATE_ON = new Set([401, 402, 403, 429])
const DEFAULT_REST_MS = 60_000

type Fetch = (input: string | URL | Request, init?: RequestInit) => Promise<Response>

export interface Rotation {
  /** Index of the key requests currently use. */
  readonly active: () => number
  readonly fetch: Fetch
}

/** How long a failed key rests: the provider's retry-after, or one minute. */
export function restMs(response: Response, now = Date.now()) {
  const header = response.headers.get("retry-after")
  if (!header) return DEFAULT_REST_MS
  const seconds = Number(header)
  if (Number.isFinite(seconds)) return Math.max(1_000, seconds * 1000)
  const date = Date.parse(header)
  return Number.isFinite(date) ? Math.max(1_000, date - now) : DEFAULT_REST_MS
}

/** Swaps a complete key, including one after an auth scheme such as `Bearer`. */
function replaceKey(value: string, from: string, to: string) {
  if (!from) return value
  if (value === from) return to
  const space = value.lastIndexOf(" ")
  return space > 0 && value.slice(space + 1) === from ? value.slice(0, space + 1) + to : value
}

function replaceInUrl(href: string, from: string, to: string) {
  if (!from || !href.includes("?")) return href
  let url: URL
  try {
    url = new URL(href)
  } catch {
    return href
  }
  let changed = false
  url.searchParams.forEach((value, name) => {
    if (value !== from) return
    url.searchParams.set(name, to)
    changed = true
  })
  return changed ? url.href : href
}

function withKey(input: string | URL | Request, init: RequestInit | undefined, original: string, key: string) {
  if (input instanceof Request) {
    const request = new Request(input, init)
    const url = replaceInUrl(request.url, original, key)
    const swapped = new Request(url, request)
    for (const [name, value] of swapped.headers) {
      swapped.headers.set(name, replaceKey(value, original, key))
    }
    return [swapped, undefined] as const
  }

  const href = typeof input === "string" ? input : input.href
  const headers = new Headers(init?.headers)
  for (const [name, value] of headers) {
    headers.set(name, replaceKey(value, original, key))
  }
  return [replaceInUrl(href, original, key), { ...init, headers }] as const
}

export function rotate(keys: readonly string[], base: Fetch, now: () => number = Date.now): Rotation {
  if (keys.length === 0) throw new Error("Key rotation requires at least one API key")
  if (keys.some((key) => typeof key !== "string" || key.length === 0)) {
    throw new Error("Key rotation requires every API key to be a non-empty string")
  }

  const original = keys[0]!
  const restingUntil = new Map<number, number>()
  let active = 0

  const nextAvailable = () => {
    for (let step = 1; step <= keys.length; step++) {
      const index = (active + step) % keys.length
      if ((restingUntil.get(index) ?? 0) <= now()) return index
    }
    return undefined
  }

  const fetch: Fetch = async (input, init) => {
    // A streamed body (including one carried by Request) cannot safely be replayed.
    const request = input instanceof Request ? new Request(input, init) : undefined
    const body = request ? request.body : init?.body
    const replayable = request ? body === null : body === undefined || body === null || typeof body === "string" || body instanceof Uint8Array
    let tries = 0

    while (true) {
      const [requestInput, requestInit] = withKey(request ?? input, request ? undefined : init, original, keys[active] ?? original)
      const response = await base(requestInput, requestInit)
      if (!ROTATE_ON.has(response.status) || !replayable || keys.length < 2) return response

      restingUntil.set(active, now() + restMs(response, now()))
      const next = nextAvailable()
      tries++
      if (next === undefined || tries >= keys.length) return response
      active = next
      if (response.body) {
        try {
          await response.body.cancel()
        } catch (cause) {
          throw new Error("Could not release the failed provider response before rotating API keys", { cause })
        }
      }
    }
  }

  return { active: () => active, fetch }
}

/** The keys of an `options.apiKeys` setting: its non-empty strings. */
export const list = (value: unknown) =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === "string" && item !== "") : []

/**
 * One rotation per provider and key list, so a resting key stays resting when the model is resolved again. The given
 * `fetch` is the one the next request goes out through.
 */
export function pool() {
  const rotations = new Map<string, { base: Fetch; readonly rotation: Rotation }>()
  return (providerID: string, keys: readonly string[], base: Fetch): Fetch => {
    const id = JSON.stringify([providerID, ...keys])
    const known = rotations.get(id)
    if (known) {
      known.base = base
      return known.rotation.fetch
    }
    const entry: { base: Fetch; readonly rotation: Rotation } = {
      base,
      rotation: rotate(keys, (input, init) => entry.base(input, init)),
    }
    rotations.set(id, entry)
    return entry.rotation.fetch
  }
}

export * as KeyRotation from "./key-rotation.js"
