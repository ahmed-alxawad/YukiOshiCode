export * as PrivateAddress from "./private-address.js"

import { lookup } from "node:dns/promises"
import * as http from "node:http"
import * as https from "node:https"
import { isIP } from "node:net"
import path from "node:path"
import { Context, Layer } from "effect"
import type { Entry } from "@yukioshi/schema/config"
import { makeGlobalNode } from "@yukioshi/util/effect/app-node"
import { privateAddressReason } from "./permission/private-address.js"

export interface Address {
  readonly address: string
  readonly family: 4 | 6
}

export interface AddressRisk extends Address {
  readonly reason: string
}

export interface Target {
  readonly url: URL
  readonly hostname: string
  readonly addresses: readonly Address[]
  readonly risks: readonly AddressRisk[]
}

export type Resolver = (hostname: string) => Promise<readonly Address[]>

/** Looks up hostnames; a service so tests can answer without real DNS. */
export class Service extends Context.Service<Service, Resolver>()("@yukioshi/PrivateAddress") {}

export const node = makeGlobalNode({ service: Service, layer: Layer.succeed(Service, resolve), deps: [] })

export const WARNING =
  "This URL resolves to a private or local network address. Fetching it can expose services that are not publicly reachable."

/** The user-global config document, the only one that may grant private-network access. */
function globalInfo(entries: readonly Entry[], configDirectory: string) {
  const root = path.resolve(configDirectory)
  const document = entries.findLast(
    (entry) =>
      entry.type === "document" && entry.path !== undefined && path.resolve(path.dirname(entry.path)) === root,
  )
  return document?.type === "document" ? document.info : undefined
}

/** Returns the last user-global setting; project config cannot opt out of private-network blocking. */
export function allowsPrivate(entries: readonly Entry[], configDirectory: string) {
  return globalInfo(entries, configDirectory)?.webfetch?.allow_private === true
}

/** True when the user-global config names this remote MCP server at this URL and lets it reach private addresses. */
export function globalServerAllowsPrivate(
  entries: readonly Entry[],
  configDirectory: string,
  name: string,
  url: string,
): boolean {
  const server = globalInfo(entries, configDirectory)?.mcp?.servers?.[name]
  return server?.type === "remote" && server.url === url && server.allow_private_address === true
}

/** Decides for a remote MCP server: webfetch's global setting applies to every server, or the server's own opt-in. */
export function mcpGrant(entries: readonly Entry[], configDirectory: string): (name: string, url: string) => boolean {
  const global = allowsPrivate(entries, configDirectory)
  return (name, url) => global || globalServerAllowsPrivate(entries, configDirectory, name, url)
}

/** True for a plain-http URL that is not on this machine: its headers and tokens would cross the network unencrypted. */
export function isCleartextRemote(url: string): boolean {
  if (!URL.canParse(url)) return false
  const parsed = new URL(url)
  if (parsed.protocol !== "http:") return false
  const host = parsed.hostname.replace(/^\[|\]$/g, "").toLowerCase()
  return !(host === "localhost" || host.endsWith(".localhost") || host === "::1" || /^127\.\d+\.\d+\.\d+$/.test(host))
}

/** Resolves a URL once and records every address it can reach. */
export async function inspect(url: URL, resolver: Resolver = resolve): Promise<Target> {
  if (url.protocol !== "http:" && url.protocol !== "https:") throw new Error("URL must use http:// or https://")
  const hostname = url.hostname.replace(/^\[|\]$/g, "")
  const family = isIP(hostname)
  const addresses = family === 0 ? await resolver(hostname) : [{ address: hostname, family: family as 4 | 6 }]
  const normalized = normalize(addresses)
  if (normalized.length === 0) throw new Error(`No IP addresses were found for ${hostname}`)
  return {
    url,
    hostname,
    addresses: normalized,
    risks: normalized.flatMap((address) => {
      const reason = privateAddressReason(address.address)
      return reason ? [{ ...address, reason }] : []
    }),
  }
}

const MAX_REDIRECTS = 5
const REDIRECTS = new Set([301, 302, 303, 307, 308])

/**
 * Follows MCP redirects only within the starting origin, checking every hop against the private-address rules.
 * Other fetch traffic keeps the pinned connection in pinnedFetch; MCP needs POST, which pinnedFetch refuses.
 */
export function remoteMcpFetch(
  base: typeof fetch = fetch,
  resolver?: Resolver,
  rules?: { readonly allowPrivate?: boolean },
): typeof fetch {
  return (async (input: Parameters<typeof fetch>[0], init?: Parameters<typeof fetch>[1]) => {
    let current = input instanceof Request ? new URL(input.url) : new URL(String(input))
    const origin = current.origin
    let request: Request | URL | string = input
    let options: RequestInit = { ...init, redirect: "manual" }

    for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
      // The user's opt-in lifts only the address rule: the scheme and the origin are still held.
      if (current.protocol !== "http:" && current.protocol !== "https:")
        throw new Error("URL must use http:// or https://")
      const target = rules?.allowPrivate ? undefined : await inspect(current, resolver)
      if (target && target.risks.length > 0) {
        throw new Error(
          `MCP server ${current.host} resolves to ${target.risks.map((risk) => `${risk.address} (${risk.reason})`).join(", ")} ` +
            "and was not contacted. To allow it, set allow_private_address on this server in your global config.",
        )
      }
      const response = await base(request, options)
      if (!REDIRECTS.has(response.status)) return response
      const location = response.headers.get("location")
      if (!location) return response
      const next = new URL(location, current)
      if (next.origin !== origin) throw new Error(`MCP server redirected to a different origin (${next.origin})`)
      await response.body?.cancel().catch(() => {})
      const toGet =
        response.status === 303 ||
        ((response.status === 301 || response.status === 302) && (options.method ?? "GET").toUpperCase() === "POST")
      current = next
      request = current
      if (toGet) options = { ...options, method: "GET", body: undefined }
    }
    throw new Error("MCP server redirected too many times")
  }) as typeof fetch
}

export function permissionMetadata(target: Target, allowPrivate: boolean) {
  return {
    private_address: {
      force_prompt: !allowPrivate,
      allow_private: allowPrivate,
      warning:
        `${WARNING} Resolved address${target.risks.length === 1 ? "" : "es"}: ` +
        `${target.risks.map((risk) => `${risk.address} (${risk.reason})`).join(", ")}.`,
      addresses: target.risks.map((risk) => ({ address: risk.address, family: risk.family, reason: risk.reason })),
    },
  }
}

/** Connects to only the addresses checked by inspect, preventing a second DNS lookup from rebinding. */
export function pinnedFetch(target: Target): typeof globalThis.fetch {
  return Object.assign((input: Request | URL | string, init?: RequestInit) => request(target, input, init), {
    preconnect: globalThis.fetch.preconnect,
  })
}

async function resolve(hostname: string): Promise<readonly Address[]> {
  const results = await lookup(hostname, { all: true, verbatim: true })
  return results.map((result) => ({ address: result.address, family: result.family as 4 | 6 }))
}

function normalize(input: readonly Address[]): Address[] {
  const seen = new Set<string>()
  const result: Address[] = []
  for (const item of input) {
    const family = isIP(item.address)
    if (family !== 4 && family !== 6) throw new Error(`Resolver returned a non-IP address: ${item.address}`)
    const address = { address: item.address, family: family as 4 | 6 }
    const key = `${address.family}:${address.address}`
    if (seen.has(key)) continue
    seen.add(key)
    result.push(address)
  }
  return result
}

function request(target: Target, input: Request | URL | string, init?: RequestInit): Promise<Response> {
  const inputUrl = input instanceof Request ? input.url : input instanceof URL ? input.href : input
  if (new URL(inputUrl).href !== target.url.href) return Promise.reject(new Error("Target changed after DNS safety check"))
  const request = input instanceof Request ? input : undefined
  const headers = new Headers(request?.headers)
  new Headers(init?.headers).forEach((value, name) => headers.set(name, value))
  const method = init?.method ?? request?.method ?? "GET"
  if (method !== "GET" && method !== "HEAD") return Promise.reject(new Error("Pinned fetch only supports GET and HEAD"))
  const client = target.url.protocol === "https:" ? https : http
  return new Promise<Response>((resolveResponse, reject) => {
    const req = client.request(target.url, {
      agent: false,
      headers: Object.fromEntries(headers.entries()),
      lookup: pinnedLookup(target.addresses),
      method,
      signal: init?.signal ?? request?.signal,
    })
    req.once("response", (response) => {
      const responseHeaders = new Headers()
      for (const [name, value] of Object.entries(response.headers)) {
        if (value === undefined) continue
        for (const entry of Array.isArray(value) ? value : [value]) responseHeaders.append(name, String(entry))
      }
      const status = response.statusCode ?? 500
      const body = [204, 205, 304].includes(status)
        ? null
        : new ReadableStream<Uint8Array>({
            start(controller) {
              response.on("data", (chunk: Buffer | Uint8Array) => {
                controller.enqueue(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength))
              })
              response.on("end", () => controller.close())
              response.on("error", (error) => controller.error(error))
            },
            cancel() {
              response.destroy()
              req.destroy()
            },
          })
      resolveResponse(new Response(body, { headers: responseHeaders, status, statusText: response.statusMessage ?? "" }))
    })
    req.once("error", reject)
    req.end()
  })
}

type Lookup = NonNullable<http.RequestOptions["lookup"]>

function pinnedLookup(addresses: readonly Address[]): Lookup {
  return (_hostname, options, callback) => {
    if (options.all)
      return callback(
        null,
        addresses.map((address) => ({ ...address })),
      )
    const first = addresses[0]
    if (!first) return callback(new Error("No checked IP address is available"), "", 0)
    return callback(null, first.address, first.family)
  }
}
