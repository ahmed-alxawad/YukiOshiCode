import { lstatSync, readlinkSync, realpathSync } from "node:fs"
import path from "node:path"
import { Effect, PlatformError } from "effect"
import type { PathRule, Profile } from "./profile"

function code(cause: unknown) {
  if (typeof cause !== "object" || cause === null || !("code" in cause)) return undefined
  return typeof cause.code === "string" ? cause.code : undefined
}

/** The real path of something that may not exist yet. */
export function resolve(input: string, seen = new Set<string>()): string {
  const target = path.resolve(input)
  if (seen.has(target)) throw Object.assign(new Error("Symlink cycle"), { code: "ELOOP" })
  seen.add(target)
  const suffix: Array<string> = []
  let ancestor = target

  while (true) {
    try {
      return path.resolve(realpathSync.native(ancestor), ...suffix)
    } catch (cause) {
      const tag = code(cause)
      if (tag !== "ENOENT" && tag !== "ENOTDIR") throw cause
      try {
        if (lstatSync(ancestor).isSymbolicLink()) {
          const link = readlinkSync(ancestor)
          return resolve(path.resolve(path.dirname(ancestor), link, ...suffix), seen)
        }
      } catch (error) {
        if (code(error) !== "ENOENT" && code(error) !== "ENOTDIR") throw error
      }
      const parent = path.dirname(ancestor)
      if (parent === ancestor) throw cause
      suffix.unshift(path.basename(ancestor))
      ancestor = parent
    }
  }
}

function attempt(input: string, method: string, fn: () => string): Effect.Effect<string, PlatformError.PlatformError> {
  return Effect.try({
    try: fn,
    catch: (cause) =>
      PlatformError.systemError({
        _tag: code(cause) === "EACCES" || code(cause) === "EPERM" ? "PermissionDenied" : "Unknown",
        module: "Sandbox",
        method,
        pathOrDescriptor: input,
        description: "Could not resolve the path",
        cause,
      }),
  })
}

export function canonicalize(input: string): Effect.Effect<string, PlatformError.PlatformError> {
  return attempt(input, "canonicalize", () => resolve(input))
}

export function canonicalizeEntry(input: string): Effect.Effect<string, PlatformError.PlatformError> {
  return attempt(input, "canonicalizeEntry", () => path.join(resolve(path.dirname(input)), path.basename(input)))
}

function normalizeRule(rule: PathRule) {
  return Effect.map(canonicalize(rule.path), (target): PathRule => ({ path: target, kind: rule.kind }))
}

export function normalize(profile: Profile): Effect.Effect<Profile, PlatformError.PlatformError> {
  return Effect.gen(function* () {
    const allowWrite = yield* Effect.forEach(profile.filesystem.allowWrite, normalizeRule)
    const denyWrite = yield* Effect.forEach(profile.filesystem.denyWrite, normalizeRule)
    const temporaryDirectory = profile.filesystem.temporaryDirectory
      ? yield* canonicalize(profile.filesystem.temporaryDirectory)
      : undefined

    const optionalWrite = yield* Effect.forEach(profile.filesystem.optionalWrite ?? [], normalizeRule)
    const reopen = yield* Effect.forEach(profile.filesystem.reopen ?? [], normalizeRule)
    const denyRead = yield* Effect.forEach(profile.filesystem.denyRead ?? [], canonicalize)
    const git = profile.filesystem.git
    const roots = yield* Effect.forEach(git?.roots ?? [], canonicalize)

    return {
      ...profile,
      filesystem: {
        allowWrite,
        givenWrite: profile.filesystem.givenWrite ?? profile.filesystem.allowWrite,
        optionalWrite,
        denyWrite,
        denyRead,
        reopen,
        ...(git ? { git: { roots, home: git.home } } : {}),
        denyNames: profile.filesystem.denyNames,
        ...(temporaryDirectory === undefined ? {} : { temporaryDirectory }),
      },
    }
  })
}

export function foldsCase(platform: NodeJS.Platform = process.platform) {
  return platform === "win32" || platform === "darwin"
}

export function hasDeniedName(
  target: string,
  names: ReadonlyArray<string>,
  platform: NodeJS.Platform = process.platform,
) {
  const fold = foldsCase(platform)
  const denied = fold ? names.map((name) => name.toLowerCase()) : names
  return target
    .split(/[\\/]/)
    .map((part) => (fold ? part.toLowerCase() : part))
    .some((part) => denied.includes(part))
}

export function matches(rule: PathRule, target: string, platform: NodeJS.Platform = process.platform) {
  const p = platform === "win32" ? path.win32 : path.posix
  const fold = foldsCase(platform)
  const relative = fold
    ? p.relative(rule.path.toLowerCase(), target.toLowerCase())
    : p.relative(rule.path, target)
  if (relative === "") return true
  if (rule.kind === "literal") return false
  return relative !== ".." && !relative.startsWith(`..${p.sep}`) && !p.isAbsolute(relative)
}

