import { Context } from "effect"

const yukioshiOrigin = /^https:\/\/([a-z0-9-]+\.)*yukioshi\.com$/

export type CorsOptions = { readonly cors?: ReadonlyArray<string> }

export const CorsConfig = Context.Reference<CorsOptions | undefined>("@yukioshi/ServerCorsConfig", {
  defaultValue: () => undefined,
})

export function isAllowedCorsOrigin(input: string | undefined, opts?: CorsOptions) {
  if (!input) return true
  if (input.startsWith("http://localhost:")) return true
  if (input.startsWith("http://127.0.0.1:")) return true
  if (input.startsWith("oc://renderer")) return true
  if (input === "tauri://localhost" || input === "http://tauri.localhost" || input === "https://tauri.localhost")
    return true
  if (yukioshiOrigin.test(input)) return true
  return opts?.cors?.includes(input) ?? false
}

export function isAllowedRequestOrigin(input: string | undefined, host: string | undefined, opts?: CorsOptions) {
  if (!input) return true
  if (host && sameHost(input, host)) return true
  return isAllowedCorsOrigin(input, opts)
}

export function isLoopbackBind(hostname: string | undefined) {
  if (!hostname) return false
  const host = hostname.toLowerCase()
  if (host === "localhost" || host === "::1" || host === "[::1]") return true
  const octets = host.split(".")
  return (
    octets.length === 4 &&
    Number(octets[0]) === 127 &&
    octets.every((octet) => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)
  )
}

export function isAllowedHost(host: string | undefined, opts?: CorsOptions) {
  if (!host) return true
  if (/[\\/\\?#@\s]/.test(host)) return false

  let name: string
  try {
    const parsed = new URL(`http://${host}`)
    if (parsed.username || parsed.password) return false
    name = parsed.hostname.toLowerCase().replace(/\.$/, "")
  } catch {
    return false
  }

  if (name === "localhost" || name.endsWith(".localhost")) return true
  if (name.startsWith("[") && name.endsWith("]")) return true
  const octets = name.split(".")
  if (
    octets.length === 4 &&
    octets.every((octet) => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)
  )
    return true

  return (
    opts?.cors?.some((origin) => {
      try {
        return new URL(origin).hostname.toLowerCase().replace(/\.$/, "") === name
      } catch {
        return false
      }
    }) ?? false
  )
}

function sameHost(origin: string, host: string) {
  try {
    return new URL(origin).host === host
  } catch {
    return false
  }
}
