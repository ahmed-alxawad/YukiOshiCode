import { existsSync } from "node:fs"
import { Effect } from "effect"
import type { Backend, Launch, Support } from "./backend"
import { assertNotInside } from "./hidden"
import { ancestors, gitProtection } from "./git"
import type { PathRule, Profile } from "./profile"
import { base } from "./seatbelt-base"
import { networkPolicy } from "./seatbelt-network"
import type { ProxyRuntime } from "./proxy"

const executable = "/usr/bin/sandbox-exec"

interface Param {
  readonly key: string
  readonly value: string
}

function filter(rule: PathRule, key: string) {
  if (rule.kind === "literal") return `(literal (param "${key}"))`
  return `(require-any (literal (param "${key}")) (subpath (param "${key}")))`
}

function escape(value: string) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
}

// Seatbelt regexes are case-sensitive, but macOS volumes are usually not: `.GIT` is the same folder as `.git`.
export function caselessName(name: string) {
  return [...name].map((char) => (/[a-z]/i.test(char) ? `[${char.toLowerCase()}${char.toUpperCase()}]` : escape(char))).join("")
}

function quote(value: string) {
  return `'${value.replaceAll("'", `'\\''`)}'`
}

function exclude(rule: PathRule, key: string) {
  if (rule.kind === "literal") return [`(require-not (literal (param "${key}")))`]
  return [`(require-not (literal (param "${key}")))`, `(require-not (subpath (param "${key}")))`]
}

function policy(profile: Profile, proxy?: ProxyRuntime) {
  const params: Array<Param> = []
  const git = gitProtection(profile.filesystem.git?.roots ?? [], profile.filesystem.git?.home ?? "")
  const literal = (value: string): PathRule => ({ path: value, kind: "literal" })
  const subtree = (value: string): PathRule => ({ path: value, kind: "subtree" })
  const writable = [
    ...profile.filesystem.allowWrite,
    ...(profile.filesystem.optionalWrite ?? []),
    ...git.writable.map(subtree),
  ]
  assertNotInside(writable, profile.filesystem.denyRead ?? [])
  const allow = writable.map((rule, index) => {
    const key = `ALLOW_WRITE_${index}`
    params.push({ key, value: rule.path })
    return filter(rule, key)
  })
  const reopen = (profile.filesystem.reopen ?? []).map((rule, index) => {
    const key = `REOPEN_${index}`
    params.push({ key, value: rule.path })
    return filter(rule, key)
  })
  const deny = [
    ...profile.filesystem.denyWrite,
    ...git.readonly.map(subtree),
    ...git.absent.map(subtree),
    ...git.links.map((link) => literal(link.path)),
  ].flatMap((rule, index) => {
    const key = `DENY_WRITE_${index}`
    params.push({ key, value: rule.path })
    const refusals = exclude(rule, key)
    // The git places are refused in a reopened folder too.
    if (index >= profile.filesystem.denyWrite.length || reopen.length === 0) return refusals
    return refusals.map((refusal) => `(require-any ${refusal} ${reopen.join(" ")})`)
  })
  const names = profile.filesystem.denyNames.map((name) => `(require-not (regex #"(^|/)${caselessName(name)}(/|$)"))`)
  const write =
    allow.length === 0
      ? ""
      : `(allow file-write*\n  (require-all\n    (require-any ${allow.join(" ")})\n    ${[...deny, ...names].join("\n    ")}\n  )\n)`
  // Later rules win, so these close what the rules above opened.
  const roots = writable.filter((rule) => rule.kind === "subtree").map((rule) => rule.path)
  const guarded = [...git.pinned, ...git.links.map((link) => link.path), ...git.readonly, ...profile.filesystem.denyWrite.map((rule) => rule.path), ...(profile.filesystem.denyRead ?? [])]
  const last = [
    // Renaming or removing a folder above a protected path would let a copy take its place.
    ...[...new Set([...git.pinned, ...ancestors(guarded, roots)])].map((value, index) => {
      params.push({ key: `PINNED_${index}`, value })
      return `(deny file-write-unlink ${filter(literal(value), `PINNED_${index}`)})`
    }),
    // Their unix sockets too: a socket is reached through the filesystem, and with the network open
    // Seatbelt would allow connecting to it.
    ...(profile.filesystem.denyRead ?? []).flatMap((value, index) => {
      params.push({ key: `HIDDEN_${index}`, value })
      const socket = escape(value).replaceAll('"', '\\"')
      return [
        `(deny file-read* file-write* ${filter(subtree(value), `HIDDEN_${index}`)})`,
        `(deny network-outbound (remote unix-socket (path-regex #"^${socket}(/|$)")))`,
      ]
    }),
  ]
  return {
    value: [
      base,
      networkPolicy(profile, proxy),
      "; reads are not confined by the file-level sandbox\n(allow file-read*)",
      write,
      ...last,
    ].join("\n"),
    params,
  }
}

export function generate(profile: Profile, launch: Launch, proxy?: ProxyRuntime): Launch {
  const generated = policy(profile, proxy)
  const args = ["-p", generated.value, ...generated.params.map((param) => `-D${param.key}=${param.value}`)]
  const command = launch.shell ? (typeof launch.shell === "string" ? launch.shell : "/bin/sh") : launch.command
  const commandArgs = launch.shell ? ["-c", [launch.command, ...launch.args.map(quote)].join(" ")] : launch.args
  args.push("--", command, ...commandArgs)
  return {
    ...launch,
    command: executable,
    args,
  }
}

const available: Support = existsSync(executable)
  ? { available: true }
  : { available: false, reason: `${executable} is not available` }

export const seatbelt: Backend = {
  support: () => available,
  prepare: (profile, launch, proxy) => Effect.succeed(generate(profile, launch, proxy)),
}
