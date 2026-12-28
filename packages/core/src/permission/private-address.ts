export * as PrivateAddress from "./private-address.js"

import { isIP } from "node:net"

/** Explains why an address must not be reached by a tool or remote connection. */
export function privateAddressReason(address: string): string | undefined {
  const family = isIP(address)
  if (family === 4) return privateIPv4Reason(address)
  if (family === 6) return privateIPv6Reason(address)
  return "invalid IP address"
}

export function isPrivateAddress(address: string) {
  return privateAddressReason(address) !== undefined
}

function privateIPv4Reason(address: string): string | undefined {
  const parts = address.split(".").map(Number)
  if (parts.length !== 4 || parts.some((value) => !Number.isInteger(value) || value < 0 || value > 255))
    return "invalid IPv4 address"
  const [first, second, third] = parts as [number, number, number, number]
  if (first === 0) return "unspecified or this-network IPv4 address"
  if (first === 10 || first === 127) return first === 127 ? "IPv4 loopback address" : "private IPv4 address"
  if (first === 100 && second >= 64 && second <= 127) return "shared IPv4 address"
  if (first === 169 && second === 254) return "IPv4 link-local address"
  if (first === 172 && second >= 16 && second <= 31) return "private IPv4 address"
  if (first === 192 && second === 168) return "private IPv4 address"
  if (first === 192 && second === 0 && third === 0) return "IETF protocol assignment IPv4 address"
  if (first === 192 && second === 0 && third === 2) return "documentation IPv4 address"
  if (first === 192 && second === 88 && third === 99) return "deprecated 6to4 relay IPv4 address"
  if (first === 198 && (second === 18 || second === 19)) return "benchmarking IPv4 address"
  if (first === 198 && second === 51 && third === 100) return "documentation IPv4 address"
  if (first === 203 && second === 0 && third === 113) return "documentation IPv4 address"
  if (first >= 224 && first <= 239) return "IPv4 multicast address"
  if (first >= 240) return "reserved IPv4 address"
  return undefined
}

function privateIPv6Reason(address: string): string | undefined {
  const words = ipv6Words(address)
  if (!words) return "invalid IPv6 address"

  const mapped = words.slice(0, 5).every((word) => word === 0) && words[5] === 0xffff
  if (mapped) {
    const detail = privateIPv4Reason(ipv4FromWords(words[6]!, words[7]!))
    return `IPv4-mapped IPv6 address${detail ? ` (${detail})` : ""}`
  }

  const nat64 = words[0] === 0x64 && words[1] === 0xff9b && words.slice(2, 6).every((word) => word === 0)
  const sixToFour = words[0] === 0x2002
  if (nat64 || sixToFour) {
    const high = nat64 ? words[6]! : words[1]!
    const low = nat64 ? words[7]! : words[2]!
    const detail = privateIPv4Reason(ipv4FromWords(high, low))
    if (detail) return `${nat64 ? "NAT64" : "6to4"} IPv6 address embedding ${detail}`
  }

  if (words[0] === 0x2001 && words[1] === 0) return "Teredo IPv6 address"
  if (words.every((word) => word === 0)) return "unspecified IPv6 address"
  if (words.slice(0, 7).every((word) => word === 0) && words[7] === 1) return "IPv6 loopback address"
  if ((words[0]! & 0xffc0) === 0xfe80) return "IPv6 link-local address"
  if ((words[0]! & 0xfe00) === 0xfc00) return "private IPv6 address"
  if ((words[0]! & 0xffc0) === 0xfec0) return "IPv6 site-local address"
  if ((words[0]! & 0xff00) === 0xff00) return "IPv6 multicast address"
  if (words.slice(0, 6).every((word) => word === 0)) return "IPv4-compatible IPv6 address"
  return undefined
}

function ipv4FromWords(high: number, low: number) {
  return `${high >>> 8}.${high & 0xff}.${low >>> 8}.${low & 0xff}`
}

function ipv6Words(input: string): number[] | undefined {
  let address = input.toLowerCase()
  if (address.includes(".")) {
    const lastColon = address.lastIndexOf(":")
    const parts = address.slice(lastColon + 1).split(".").map(Number)
    if (parts.length !== 4 || parts.some((part) => !Number.isInteger(part) || part < 0 || part > 255)) return undefined
    const [a, b, c, d] = parts as [number, number, number, number]
    address = `${address.slice(0, lastColon + 1)}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`
  }

  const groups = address.split("::")
  if (groups.length > 2) return undefined
  const before = groups[0] ? groups[0].split(":") : []
  const after = groups.length === 2 && groups[1] ? groups[1].split(":") : []
  const missing = 8 - before.length - after.length
  if ((groups.length === 1 && missing !== 0) || (groups.length === 2 && missing < 1)) return undefined
  const parts = groups.length === 1 ? before : [...before, ...Array(missing).fill("0"), ...after]
  if (parts.length !== 8 || parts.some((part) => !/^[0-9a-f]{1,4}$/.test(part))) return undefined
  return parts.map((part) => Number.parseInt(part, 16))
}

/** Explains to an unattended run why a private-network request was refused, and how to allow it. */
export function refusalText(action: string, resources: readonly string[]): string {
  return (
    `${action} of ${resources.join(", ")} was refused: it resolves to a private or local address. ` +
    "Unattended runs cannot approve that, so it is refused before connecting. " +
    'To allow private fetches yourself, set "webfetch": { "allow_private": true } in your global config file; ' +
    "otherwise use a public URL."
  )
}
