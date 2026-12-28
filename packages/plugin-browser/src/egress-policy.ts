export * as EgressPolicy from "./egress-policy.js"

import { constants } from "node:fs"
import { open } from "node:fs/promises"
import { isIP, type Socket } from "node:net"
import { networkInterfaces } from "node:os"
import path from "node:path"
import type { Browser } from "./rpc.js"

export type AddressClass = "public" | "loopback" | "private" | "metadata" | "reserved"
export type PinnableAddressClass = "public" | "loopback" | "private"
export type LocalAddressClass = "loopback" | "private"

/** Hard cap on sticky public hostname pins; full table fails closed on new public hosts without evicting history. */
export const DEFAULT_MAX_PUBLIC_PINS = 65_536

/** Hard cap on sticky local (loopback/private) hostname pins, isolated from public-host traffic. */
export const DEFAULT_MAX_LOCAL_PINS = 4_096

/** Maximum OS hosts file size parsed for automatic loopback alias authorization (1 MiB). */
const MAX_HOSTS_FILE_BYTES = 1024 * 1024

export interface PinStore {
  readonly publicPins: Map<string, "public">
  readonly localPins: Map<string, LocalAddressClass>
  readonly maxPublicPins: number
  readonly maxLocalPins: number
}

export function createPinStore(
  options: { readonly maxPublicPins?: number; readonly maxLocalPins?: number } = {},
): PinStore {
  return {
    publicPins: new Map(),
    localPins: new Map(),
    maxPublicPins: options.maxPublicPins ?? DEFAULT_MAX_PUBLIC_PINS,
    maxLocalPins: options.maxLocalPins ?? DEFAULT_MAX_LOCAL_PINS,
  }
}

export type ResolvedAddress = {
  readonly address: string
  readonly family: 4 | 6
}

export type Resolver = (host: string) => Promise<readonly ResolvedAddress[]>

export type PolicyDecision =
  | { readonly allowed: true; readonly addressClass: AddressClass }
  | { readonly allowed: false; readonly reason: string; readonly addressClass: AddressClass }

export class EgressDeniedError extends Error {
  readonly code = "POLICY_DENIED" as const
  constructor(message: string) {
    super(message)
    this.name = "EgressDeniedError"
  }
}

/**
 * Non-HTTP infrastructure and management ports refused on loopback and private targets so a loaded
 * page cannot reach local SSH, mail, SMB, Docker, or Kubernetes control planes.
 */
export const BLOCKED_MANAGEMENT_PORTS: ReadonlySet<number> = new Set([
  22,
  23,
  25,
  111,
  135,
  137,
  138,
  139,
  445,
  2375,
  2376,
  6443,
  10250,
])

const METADATA_HOSTS: ReadonlySet<string> = new Set([
  "metadata",
  "metadata.google.internal",
  "metadata.goog",
  "instance-data",
  "instance-data.ec2.internal",
  "metadata.azure.internal",
  "metadata.packet.net",
  "metadata.platformequinix.com",
])

export interface AttachmentPolicyOptions {
  /** Server-owned local ports (such as the YukiOshi HTTP API itself) that page traffic must never reach. */
  readonly reservedLocalPorts?: () => ReadonlySet<number>
  /** Explicit server policy permitting non-management private/RFC1918/ULA LAN targets. Default false. */
  readonly allowPrivateLan?: boolean
  /** Shared process-wide sticky pin store separating public and local capacities (never evicted). */
  readonly pinStore?: PinStore
  /** Override OS hosts file path (tests). Defaults to `/etc/hosts` or Windows `drivers/etc/hosts`. */
  readonly hostsFilePath?: string
  /** Custom DNS resolver (tests). Defaults to Node's `dns.lookup(host, { all: true, verbatim: true })`. */
  readonly resolve?: Resolver
  /** Addresses of this computer's interfaces (tests). Defaults to `os.networkInterfaces()`, read at every check. */
  readonly ownAddresses?: () => readonly string[]
}

export type AttachmentPolicy = ReturnType<typeof makePolicy>

export function readAllowPrivateLanEnv(env: Readonly<Record<string, string | undefined>> = process.env) {
  const value = env.YUKIOSHI_BROWSER_ALLOW_PRIVATE_LAN?.trim().toLowerCase()
  return value === "1" || value === "true" || value === "yes"
}

export function makePolicy(options: AttachmentPolicyOptions = {}) {
  const granted = new Map<string, Set<number>>()
  const allowPrivateLan = options.allowPrivateLan ?? readAllowPrivateLanEnv()
  const reservedLocalPorts = options.reservedLocalPorts ?? (() => new Set<number>())
  const pinStore = options.pinStore ?? createPinStore()
  const hostsFilePath = options.hostsFilePath ?? defaultHostsFilePath()
  const ownAddressSource = options.ownAddresses ?? systemOwnAddresses

  const isReservedPort = (port: number) => BLOCKED_MANAGEMENT_PORTS.has(port) || reservedLocalPorts().has(port)

  const isGranted = (host: string, port: number) => granted.get(normalizeHost(host))?.has(port) ?? false

  const lookupPin = (normalized: string): PinnableAddressClass | undefined =>
    pinStore.publicPins.get(normalized) ?? pinStore.localPins.get(normalized)

  /** Reads this computer's own addresses now. A list that cannot be read refuses the target. */
  const readOwnAddresses = (): ReadonlySet<string> => {
    let addresses: readonly string[]
    try {
      addresses = ownAddressSource()
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error)
      throw new EgressDeniedError(
        `Target blocked by egress policy: could not read this computer's network addresses (${detail}).`,
      )
    }
    return new Set(addresses.map(addressKey).filter((key): key is string => key !== undefined))
  }

  const evaluateAddressInternal = (
    host: string,
    port: number,
    address: string,
    own: ReadonlySet<string>,
    hostsLoopback?: ReadonlySet<string>,
  ): PolicyDecision => {
    const normalized = normalizeHost(host)
    if (!normalized || isMetadataHost(normalized)) {
      return { allowed: false, addressClass: "metadata", reason: "Target blocked by egress policy: metadata target." }
    }
    const cls = classifyAddress(address, own)
    if (cls === "metadata" || cls === "reserved") {
      return {
        allowed: false,
        addressClass: cls,
        reason: "Target blocked by egress policy: reserved target address.",
      }
    }
    // Enforce RFC 6761 strictly before grants or private-LAN opt-in: .localhost may ONLY resolve
    // to direct loopback addresses (127.0.0.0/8, ::1, or ::ffff:127.0.0.0/8), never public, private,
    // or IPv6 transition prefixes.
    if (isReservedLocalhostDomain(normalized) && !isDirectLoopbackAddress(address)) {
      return {
        allowed: false,
        addressClass: cls,
        reason: "Target blocked by egress policy: .localhost must resolve to loopback.",
      }
    }
    if (cls === "loopback") {
      if (isReservedPort(port)) {
        return {
          allowed: false,
          addressClass: cls,
          reason: "Target blocked by egress policy: protected local port.",
        }
      }
      const hostsAuthorized = isDirectLoopbackAddress(address) && (hostsLoopback?.has(normalized) ?? false)
      // Loopback needs a grant for this exact host and port, made by the user or by an agent the user allowed to
      // open that address in this session. A name (not an IP) that resolves to loopback also needs its OS hosts-file entry.
      const isName = parseIpLiteral(normalized) === undefined
      if (isGranted(normalized, port) && (!isName || isLoopbackHostName(normalized) || hostsAuthorized)) {
        return { allowed: true, addressClass: cls }
      }
      return {
        allowed: false,
        addressClass: cls,
        reason: "Target blocked by egress policy: loopback target is not authorized.",
      }
    }
    if (cls === "private") {
      if (isReservedPort(port)) {
        return {
          allowed: false,
          addressClass: cls,
          reason: "Target blocked by egress policy: protected private port.",
        }
      }
      if (allowPrivateLan || isGranted(normalized, port)) {
        return { allowed: true, addressClass: cls }
      }
      return {
        allowed: false,
        addressClass: cls,
        reason: "Target blocked by egress policy: private network target is not authorized.",
      }
    }
    return { allowed: true, addressClass: "public" }
  }

  /**
   * Checks every resolved address and returns the one class they all share. A host that answers
   * with a public and a local address at once is refused.
   */
  const verifyAddresses = async (
    normalized: string,
    port: number,
    resolved: readonly ResolvedAddress[],
    own: ReadonlySet<string>,
    literal: boolean,
  ): Promise<PinnableAddressClass> => {
    // Consult the OS hosts-file snapshot whenever a custom hostname resolves to direct loopback,
    // regardless of whether a navigation grant is also present.
    const needsHostsCheck =
      !literal &&
      !isLoopbackHostName(normalized) &&
      resolved.some((candidate) => isDirectLoopbackAddress(candidate.address))
    const hostsLoopback = needsHostsCheck ? await loadHostsLoopbackSet(hostsFilePath) : undefined

    // Every resolved address must pass policy AND share one uniform class so dual-record DNS
    // responses cannot smuggle loopback or private addresses beside a public record.
    let uniformClass: PinnableAddressClass | undefined
    for (const candidate of resolved) {
      const decision = evaluateAddressInternal(normalized, port, candidate.address, own, hostsLoopback)
      if (!decision.allowed) throw new EgressDeniedError(decision.reason)
      if (
        decision.addressClass !== "public" &&
        decision.addressClass !== "loopback" &&
        decision.addressClass !== "private"
      ) {
        throw new EgressDeniedError("Target blocked by egress policy: reserved target address.")
      }
      if (uniformClass === undefined) {
        uniformClass = decision.addressClass
      } else if (uniformClass !== decision.addressClass) {
        throw new EgressDeniedError("Target blocked by egress policy: mixed address classes.")
      }
    }
    if (!uniformClass) throw new EgressDeniedError("Target blocked by egress policy: unclassified target.")
    return uniformClass
  }

  return {
    /**
     * Grants one attachment access to an explicit private preview host/port (and optional HMR ports).
     * Refuses reserved metadata hostnames/IPs and management or server-owned ports.
     */
    check(host: string, port: number, extraPorts: readonly number[] = []) {
      const normalized = normalizeHost(host)
      if (!normalized || isMetadataHost(normalized)) {
        throw new EgressDeniedError(`Cannot grant reserved metadata host: ${host}`)
      }
      const literal = parseIpLiteral(normalized)
      if (literal) {
        const cls = classifyIp(literal.address)
        if (cls === "metadata" || cls === "reserved") {
          throw new EgressDeniedError(`Cannot grant reserved address: ${host}`)
        }
      }
      const ports = [port, ...extraPorts]
      for (const candidate of ports) {
        if (!Number.isInteger(candidate) || candidate < 1 || candidate > 65_535) {
          throw new EgressDeniedError(`Invalid port in grant: ${candidate}`)
        }
        if (isReservedPort(candidate)) {
          throw new EgressDeniedError(`Cannot grant protected management port ${candidate}.`)
        }
      }
    },

    grant(host: string, port: number, extraPorts: readonly number[] = []) {
      this.check(host, port, extraPorts)
      const normalized = normalizeHost(host)
      const ports = [port, ...extraPorts]
      const existing = granted.get(normalized) ?? new Set<number>()
      ports.forEach((candidate) => existing.add(candidate))
      granted.set(normalized, existing)
    },

    evaluateAddress(host: string, port: number, address: string): PolicyDecision {
      return evaluateAddressInternal(host, port, address, readOwnAddresses())
    },

    /**
     * Resolves `target.host` once on the server, validates EVERY resolved address against policy,
     * enforces single-class answers and sticky process-wide class pins (never admitting a host
     * without recording its class), and returns the complete verified list.
     */
    async resolveTarget(target: Browser.TunnelTarget, signal?: AbortSignal): Promise<readonly ResolvedAddress[]> {
      const normalized = normalizeHost(target.host)
      if (!normalized) throw new EgressDeniedError("Target blocked by egress policy: empty target host.")
      if (isMetadataHost(normalized)) {
        throw new EgressDeniedError("Target blocked by egress policy: metadata target.")
      }
      const literal = parseIpLiteral(normalized)
      const own = readOwnAddresses()
      const resolved = literal ? [literal] : await (options.resolve ?? defaultResolve)(normalized)
      if (signal?.aborted) throw new Error("Browser tunnel connection was cancelled.")
      if (resolved.length === 0) {
        throw new Error(`Could not resolve target host: ${normalized}`)
      }
      const uniformClass = await verifyAddresses(normalized, target.port, resolved, own, literal !== undefined)
      if (signal?.aborted) throw new Error("Browser tunnel connection was cancelled.")

      // Sticky process-wide class pin for every non-literal, non-*.localhost hostname.
      // Separate public and local maps guarantee:
      // 1. No host capable of changing class is ever admitted without recording its history.
      // 2. Public-name exhaustion cannot starve local (hosts-file or granted) dev previews.
      if (!literal && !isLoopbackHostName(normalized)) {
        const pinned = lookupPin(normalized)
        if (pinned === undefined) {
          if (uniformClass === "public") {
            if (pinStore.publicPins.size >= pinStore.maxPublicPins) {
              throw new EgressDeniedError("Target blocked by egress policy: DNS pin capacity exceeded.")
            }
            pinStore.publicPins.set(normalized, "public")
          } else {
            if (pinStore.localPins.size >= pinStore.maxLocalPins) {
              throw new EgressDeniedError("Target blocked by egress policy: local DNS pin capacity exceeded.")
            }
            pinStore.localPins.set(normalized, uniformClass)
          }
        } else if (pinned !== uniformClass) {
          throw new EgressDeniedError("Target blocked by egress policy: DNS address class changed.")
        }
      }
      return resolved
    },

    /**
     * Runs the address checks again on the addresses about to be connected, with this computer's
     * interface list read now. `resolveAndConnect` calls it right before connecting, so a change
     * after `resolveTarget` counts. Pins are not touched.
     */
    async recheckBeforeConnect(target: Browser.TunnelTarget, resolved: readonly ResolvedAddress[]): Promise<void> {
      const normalized = normalizeHost(target.host)
      const own = readOwnAddresses()
      await verifyAddresses(normalized, target.port, resolved, own, parseIpLiteral(normalized) !== undefined)
    },
  }
}

/**
 * Connects only to verified IPs. The socket selects a reachable address when a host has several.
 */
export async function resolveAndConnect(
  target: Browser.TunnelTarget,
  policy: AttachmentPolicy,
  options: { readonly signal?: AbortSignal; readonly timeoutMs?: number } = {},
): Promise<Socket> {
  if (options.signal?.aborted) throw new Error("Browser tunnel connection was cancelled.")
  const verified = await policy.resolveTarget(target, options.signal)
  if (options.signal?.aborted) throw new Error("Browser tunnel connection was cancelled.")
  await policy.recheckBeforeConnect(target, verified)
  const { createConnection } = await import("node:net")
  const socket = createConnection({
    host: verified.length === 1 ? verified[0].address : target.host,
    autoSelectFamily: true,
    lookup: (_host, options, callback) => {
      if (options.all) return callback(null, [...verified])
      callback(null, verified[0].address, verified[0].family)
    },
    port: target.port,
    allowHalfOpen: true,
  })
  const timeoutMs = options.timeoutMs ?? 10_000
  return await new Promise<Socket>((resolve, reject) => {
    const timer = setTimeout(() => {
      cleanup()
      socket.destroy()
      reject(new Error("Browser tunnel target connection timed out."))
    }, timeoutMs)
    const onAbort = () => {
      cleanup()
      socket.destroy()
      reject(new Error("Browser tunnel connection was cancelled."))
    }
    const onConnect = () => {
      cleanup()
      socket.setNoDelay(true)
      resolve(socket)
    }
    const onError = (error: Error) => {
      cleanup()
      socket.destroy()
      reject(error)
    }
    const onClose = () => {
      cleanup()
      reject(new Error("Browser tunnel closed while connecting."))
    }
    const cleanup = () => {
      clearTimeout(timer)
      options.signal?.removeEventListener("abort", onAbort)
      socket.off("connect", onConnect)
      socket.off("error", onError)
      socket.off("close", onClose)
    }
    options.signal?.addEventListener("abort", onAbort, { once: true })
    socket.once("connect", onConnect)
    socket.once("error", onError)
    socket.once("close", onClose)
    if (options.signal?.aborted) onAbort()
  })
}

async function defaultResolve(host: string): Promise<readonly ResolvedAddress[]> {
  const { lookup } = await import("node:dns/promises")
  const results = await lookup(host, { all: true, verbatim: true })
  return results
    .filter((entry): entry is { address: string; family: 4 | 6 } => entry.family === 4 || entry.family === 6)
    .map((entry) => ({ address: entry.address, family: entry.family }))
}

export function normalizeHost(host: string) {
  return host.trim().replace(/^\[|\]$/g, "").replace(/\.+$/, "").toLowerCase()
}

export function isMetadataHost(host: string) {
  const normalized = normalizeHost(host)
  return METADATA_HOSTS.has(normalized) || normalized.endsWith(".metadata.google.internal")
}

function isReservedLocalhostDomain(normalized: string) {
  return normalized === "localhost" || normalized.endsWith(".localhost")
}

export function isLoopbackHostName(host: string) {
  const normalized = normalizeHost(host)
  if (isReservedLocalhostDomain(normalized)) return true
  const literal = parseIpLiteral(normalized)
  return literal !== undefined && isDirectLoopbackAddress(literal.address)
}

/**
 * Strict direct-loopback check used for positive authorization (`.localhost` and OS hosts-file
 * entries): accepts ONLY standard IPv4 `127.0.0.0/8`, IPv6 `::1`, and IPv4-mapped IPv6
 * `::ffff:127.0.0.0/8`. Never treats NAT64 (`64:ff9b::/96`), 6to4 (`2002::/16`), or nonstandard
 * numeric spellings as positive loopback authorization.
 */
export function isDirectLoopbackAddress(input: string): boolean {
  const trimmed = input.trim().toLowerCase()
  if (!trimmed || trimmed.includes("%")) return false
  const kind = isIP(trimmed)
  if (kind === 4) return (parseIpv4(trimmed) >>> 24) === 127
  if (kind === 6) {
    const groups = parseIpv6(trimmed)
    if (!groups) return false
    const hi0 = groups[0] | groups[1] | groups[2] | groups[3] | groups[4] | groups[5] | groups[6]
    if (hi0 === 0 && groups[7] === 1) return true
    if (
      groups[0] === 0 &&
      groups[1] === 0 &&
      groups[2] === 0 &&
      groups[3] === 0 &&
      groups[4] === 0 &&
      groups[5] === 0xffff
    ) {
      return (groups[6] >>> 8) === 127
    }
  }
  return false
}

function defaultHostsFilePath() {
  if (process.platform === "win32") {
    const root = process.env.SystemRoot || process.env.windir || "C:\\Windows"
    return path.join(root, "System32", "drivers", "etc", "hosts")
  }
  return "/etc/hosts"
}

type HostsCacheEntry = {
  readonly dev: bigint
  readonly ino: bigint
  readonly mtimeNs: bigint
  readonly ctimeNs: bigint
  readonly size: bigint
  readonly hosts: ReadonlySet<string>
}

const hostsCache = new Map<string, HostsCacheEntry>()
const inFlightHostsLoads = new Map<string, Promise<ReadonlySet<string>>>()

/**
 * Parses an OS hosts file and returns the set of normalized hostnames UNAMBIGUOUSLY mapped to
 * direct loopback addresses (`127.0.0.0/8`, `::1`, `::ffff:127.0.0.0/8`). Rejects nonstandard
 * numeric spellings and transition prefixes (NAT64/6to4), and excludes any hostname that also
 * appears with a non-loopback IP anywhere in the file.
 */
export function parseHostsLoopbackEntries(content: string): ReadonlySet<string> {
  const stripped = content.charCodeAt(0) === 0xfeff ? content.slice(1) : content
  const loopbackHosts = new Set<string>()
  const nonLoopbackHosts = new Set<string>()
  for (const rawLine of stripped.split(/\r?\n/u)) {
    const commentIndex = rawLine.indexOf("#")
    const line = (commentIndex >= 0 ? rawLine.slice(0, commentIndex) : rawLine).trim()
    if (!line) continue
    const tokens = line.split(/\s+/u)
    if (tokens.length < 2) continue
    const isLoopback = isDirectLoopbackAddress(tokens[0])
    for (let i = 1; i < tokens.length; i += 1) {
      const alias = normalizeHost(tokens[i])
      if (!alias || isMetadataHost(alias) || parseIpLiteral(alias) !== undefined) continue
      if (isLoopback) {
        loopbackHosts.add(alias)
      } else {
        nonLoopbackHosts.add(alias)
      }
    }
  }
  for (const conflicted of nonLoopbackHosts) {
    loopbackHosts.delete(conflicted)
  }
  return loopbackHosts
}

/**
 * Opens the OS hosts file once, validates it via `fstat` on the open descriptor (regular file,
 * `<= 1 MiB`), reads at most `1 MiB + 1` bytes from the handle, caches by file identity + ns
 * timestamps, and coalesces concurrent loads per path.
 */
export async function loadHostsLoopbackSet(hostsPath: string = defaultHostsFilePath()): Promise<ReadonlySet<string>> {
  const pending = inFlightHostsLoads.get(hostsPath)
  if (pending) return pending
  const task = loadHostsLoopbackUncached(hostsPath).finally(() => {
    inFlightHostsLoads.delete(hostsPath)
  })
  inFlightHostsLoads.set(hostsPath, task)
  return task
}

async function loadHostsLoopbackUncached(hostsPath: string): Promise<ReadonlySet<string>> {
  let handle
  try {
    const flags = process.platform === "win32" ? "r" : constants.O_RDONLY | constants.O_NONBLOCK
    handle = await open(hostsPath, flags)
  } catch {
    hostsCache.delete(hostsPath)
    return new Set()
  }
  try {
    const info = await handle.stat({ bigint: true })
    if (!info.isFile() || info.size > BigInt(MAX_HOSTS_FILE_BYTES)) {
      hostsCache.delete(hostsPath)
      return new Set()
    }
    const cached = hostsCache.get(hostsPath)
    if (
      cached &&
      cached.dev === info.dev &&
      cached.ino === info.ino &&
      cached.mtimeNs === info.mtimeNs &&
      cached.ctimeNs === info.ctimeNs &&
      cached.size === info.size
    ) {
      return cached.hosts
    }
    const buf = Buffer.allocUnsafe(MAX_HOSTS_FILE_BYTES + 1)
    let total = 0
    while (total < buf.length) {
      const { bytesRead } = await handle.read(buf, total, buf.length - total, total)
      if (bytesRead === 0) break
      total += bytesRead
    }
    if (total > MAX_HOSTS_FILE_BYTES) {
      hostsCache.delete(hostsPath)
      return new Set()
    }
    const hosts = parseHostsLoopbackEntries(buf.subarray(0, total).toString("utf8"))
    if (hostsCache.size >= 16) hostsCache.clear()
    hostsCache.set(hostsPath, {
      dev: info.dev,
      ino: info.ino,
      mtimeNs: info.mtimeNs,
      ctimeNs: info.ctimeNs,
      size: info.size,
      hosts,
    })
    return hosts
  } catch {
    return new Set()
  } finally {
    await handle.close().catch(() => undefined)
  }
}

/**
 * Parses IPv4 (including decimal, octal, hex, and shorthand forms via WHATWG URL canonicalization)
 * and IPv6 literals (with optional zone IDs stripped for classification).
 */
export function parseIpLiteral(host: string): ResolvedAddress | undefined {
  const normalized = normalizeHost(host)
  if (!normalized) return undefined
  // Strip IPv6 zone identifier if present (e.g. fe80::1%eth0)
  const zoneIndex = normalized.indexOf("%")
  const bare = zoneIndex >= 0 ? normalized.slice(0, zoneIndex) : normalized
  const kind = isIP(bare)
  if (kind === 4) return { address: bare, family: 4 }
  if (kind === 6) return { address: bare, family: 6 }
  // Catch non-standard IPv4 forms like 2130706433, 0x7f000001, 0177.0.0.1, 127.1
  if (!bare.includes(":") && /^[0-9a-fx.]+$/i.test(bare)) {
    const parsed = URL.parse(`http://${bare}/`)
    if (parsed && isIP(parsed.hostname) === 4) return { address: parsed.hostname, family: 4 }
  }
  return undefined
}

export function classifyIp(input: string): AddressClass {
  const zoneIndex = input.indexOf("%")
  const address = (zoneIndex >= 0 ? input.slice(0, zoneIndex) : input).trim().toLowerCase()
  const kind = isIP(address)
  if (kind === 4) return classifyIpv4(parseIpv4(address))
  if (kind === 6) return classifyIpv6(parseIpv6(address))
  return "reserved"
}

/** The addresses of this computer's interfaces, as the operating system lists them now. */
function systemOwnAddresses(): readonly string[] {
  return Object.values(networkInterfaces()).flatMap((entries) => (entries ?? []).map((entry) => entry.address))
}

function withoutZone(address: string): string {
  const zoneIndex = address.indexOf("%")
  return zoneIndex >= 0 ? address.slice(0, zoneIndex) : address
}

/** Canonical key of an IP literal, so that the spellings of one address compare equal. */
function addressKey(address: string): string | undefined {
  const bare = withoutZone(address).trim().toLowerCase()
  const kind = isIP(bare)
  if (kind === 4) return `4:${parseIpv4(bare)}`
  if (kind === 6) {
    const groups = parseIpv6(bare)
    return groups ? `6:${Array.from(groups).join(":")}` : undefined
  }
  return undefined
}

/** True for one of this computer's own addresses, or for the IPv4 address inside its transition form. */
function isOwnAddress(address: string, own: ReadonlySet<string>): boolean {
  const key = addressKey(address)
  if (key !== undefined && own.has(key)) return true
  const groups = isIP(withoutZone(address)) === 6 ? parseIpv6(withoutZone(address).trim().toLowerCase()) : undefined
  const inner = groups ? embeddedIpv4(groups) : undefined
  return inner !== undefined && own.has(`4:${inner}`)
}

/**
 * An own address is loopback whatever its range, so a page cannot reach this computer's services
 * through a public or LAN address. Metadata and reserved addresses keep their class.
 */
function classifyAddress(address: string, own: ReadonlySet<string>): AddressClass {
  const cls = classifyIp(address)
  if (cls === "metadata" || cls === "reserved") return cls
  return isOwnAddress(address, own) ? "loopback" : cls
}

/**
 * The IPv4 address inside a transition or compatibility form: IPv4-mapped, SIIT, IPv4-compatible
 * (::a.b.c.d), NAT64 (64:ff9b::/96), 6to4 (2002::/16), and Teredo (2001:0::/32, whose client
 * address is stored inverted). Returns the address as an unsigned 32-bit number.
 */
function embeddedIpv4(groups: Uint16Array): number | undefined {
  const mapped =
    groups[0] === 0 &&
    groups[1] === 0 &&
    groups[2] === 0 &&
    groups[3] === 0 &&
    ((groups[4] === 0 && groups[5] === 0xffff) || (groups[4] === 0xffff && groups[5] === 0))
  const compatible =
    groups[0] === 0 && groups[1] === 0 && groups[2] === 0 && groups[3] === 0 && groups[4] === 0 && groups[5] === 0
  const nat64 =
    groups[0] === 0x0064 &&
    groups[1] === 0xff9b &&
    groups[2] === 0 &&
    groups[3] === 0 &&
    groups[4] === 0 &&
    groups[5] === 0
  if (mapped || compatible || nat64) return ((groups[6] << 16) | groups[7]) >>> 0
  if (groups[0] === 0x2002) return ((groups[1] << 16) | groups[2]) >>> 0
  if (groups[0] === 0x2001 && groups[1] === 0) return (((groups[6] ^ 0xffff) << 16) | (groups[7] ^ 0xffff)) >>> 0
  return undefined
}

function parseIpv4(address: string): number {
  const parts = address.split(".")
  return (
    (((Number(parts[0]) << 24) >>> 0) |
      ((Number(parts[1]) << 16) >>> 0) |
      ((Number(parts[2]) << 8) >>> 0) |
      (Number(parts[3]) >>> 0)) >>>
    0
  )
}

function classifyIpv4(ip: number): AddressClass {
  const a = (ip >>> 24) & 0xff
  const b = (ip >>> 16) & 0xff
  const c = (ip >>> 8) & 0xff
  const d = ip & 0xff
  // 0.0.0.0/8 ("this network") and 240.0.0.0/4 (reserved + broadcast) + 224.0.0.0/4 (multicast)
  if (a === 0 || a >= 224) return "reserved"
  // 127.0.0.0/8 loopback
  if (a === 127) return "loopback"
  // Cloud metadata & link-local: 169.254.0.0/16 (AWS/GCP/Azure/DigitalOcean) & Alibaba 100.100.100.200
  if (a === 169 && b === 254) return "metadata"
  if (a === 100 && b === 100 && c === 100 && d === 200) return "metadata"
  // RFC 1918 private LAN + RFC 6598 CGNAT (100.64.0.0/10, e.g. Tailscale)
  if (a === 10) return "private"
  if (a === 172 && b >= 16 && b <= 31) return "private"
  if (a === 192 && b === 168) return "private"
  if (a === 100 && b >= 64 && b <= 127) return "private"
  // IANA special-purpose ranges that are not local networks: 192.0.0.0/24, the TEST-NET
  // documentation blocks, 192.88.99.0/24 (6to4 relay anycast) and benchmarking 198.18.0.0/15.
  if (a === 192 && b === 0 && (c === 0 || c === 2)) return "reserved"
  if (a === 192 && b === 88 && c === 99) return "reserved"
  if (a === 198 && b === 51 && c === 100) return "reserved"
  if (a === 203 && b === 0 && c === 113) return "reserved"
  if (a === 198 && (b & 0xfe) === 18) return "reserved"
  return "public"
}

function parseIpv6(address: string): Uint16Array | undefined {
  let normalized = address
  // Handle embedded IPv4 suffix (e.g. ::ffff:127.0.0.1 or 64:ff9b::169.254.169.254)
  const lastColon = normalized.lastIndexOf(":")
  if (lastColon >= 0 && normalized.slice(lastColon + 1).includes(".")) {
    const ipv4Text = normalized.slice(lastColon + 1)
    if (isIP(ipv4Text) !== 4) return undefined
    const v4 = parseIpv4(ipv4Text)
    const hi = ((v4 >>> 16) & 0xffff).toString(16)
    const lo = (v4 & 0xffff).toString(16)
    normalized = `${normalized.slice(0, lastColon)}:${hi}:${lo}`
  }
  const halves = normalized.split("::")
  if (halves.length > 2) return undefined
  const left = halves[0] ? halves[0].split(":").filter(Boolean) : []
  const right = halves.length === 2 && halves[1] ? halves[1].split(":").filter(Boolean) : []
  const total = left.length + right.length
  if (halves.length === 1 && total !== 8) return undefined
  if (halves.length === 2 && total > 7) return undefined
  const out = new Uint16Array(8)
  for (let i = 0; i < left.length; i += 1) out[i] = parseInt(left[i], 16)
  const rightOffset = 8 - right.length
  for (let i = 0; i < right.length; i += 1) out[rightOffset + i] = parseInt(right[i], 16)
  return out
}

function classifyIpv6(groups: Uint16Array | undefined): AddressClass {
  if (!groups) return "reserved"
  // Unspecified ::
  let allZero = true
  for (let i = 0; i < 8; i += 1) {
    if (groups[i] !== 0) {
      allZero = false
      break
    }
  }
  if (allZero) return "reserved"
  // Loopback ::1
  if (
    groups[0] === 0 &&
    groups[1] === 0 &&
    groups[2] === 0 &&
    groups[3] === 0 &&
    groups[4] === 0 &&
    groups[5] === 0 &&
    groups[6] === 0 &&
    groups[7] === 1
  ) {
    return "loopback"
  }
  // Mapped, compatible, NAT64, 6to4 and Teredo forms are judged by the IPv4 address inside
  const inner = embeddedIpv4(groups)
  if (inner !== undefined) return classifyIpv4(inner)
  // Multicast ff00::/8 and RFC 6666 Discard-Only 100::/64
  if ((groups[0] & 0xff00) === 0xff00) return "reserved"
  if (groups[0] === 0x0100 && groups[1] === 0 && groups[2] === 0 && groups[3] === 0) return "reserved"
  // RFC 8215 local-use NAT64 64:ff9b:1::/48 (variable RFC 6052 prefix lengths)
  if (groups[0] === 0x0064 && groups[1] === 0xff9b && groups[2] === 1) return "reserved"
  // Link-local fe80::/10 (and deprecated site-local fec0::/10)
  if ((groups[0] & 0xffc0) === 0xfe80 || (groups[0] & 0xffc0) === 0xfec0) return "metadata"
  // AWS IMDS IPv6 fd00:ec2::254
  if (
    groups[0] === 0xfd00 &&
    groups[1] === 0x0ec2 &&
    groups[2] === 0 &&
    groups[3] === 0 &&
    groups[4] === 0 &&
    groups[5] === 0 &&
    groups[6] === 0 &&
    groups[7] === 0x0254
  ) {
    return "metadata"
  }
  // Unique Local Addresses fc00::/7
  if ((groups[0] & 0xfe00) === 0xfc00) return "private"
  // IETF protocol assignments 2001::/23 (Teredo is classified above, benchmarking and ORCHID are
  // in it too), documentation 2001:db8::/32 and 3fff::/20, and SRv6 segment identifiers 5f00::/16
  if (groups[0] === 0x2001 && (groups[1] & 0xfe00) === 0) return "reserved"
  if (groups[0] === 0x2001 && groups[1] === 0x0db8) return "reserved"
  if (groups[0] === 0x3fff && (groups[1] & 0xf000) === 0) return "reserved"
  if (groups[0] === 0x5f00) return "reserved"
  return "public"
}
