export * as FileProtection from "./file-protection.js"

import { readlinkSync, realpathSync } from "node:fs"
import path from "path"
import { FSUtil } from "@yukioshi/util/fs-util"
import type { Location } from "./location.js"
import { SafetyGuards } from "./permission/guards.js"

// The permission rules judge a path as it is written, and a search names only its pattern. These checks judge the
// place a path really lands on, and the files a search found.

// As many links as the kernel follows before it gives up.
const MAX_LINK_HOPS = 40

function linkText(file: string) {
  try {
    return readlinkSync(file)
  } catch {
    return undefined
  }
}

/**
 * Real path of the deepest existing ancestor, with the missing tail re-attached. A link whose target does not exist
 * yet is followed too, since writing through it creates the target. Undefined for a link loop. This server only.
 */
export function realTarget(target: string, hops = 0): string | undefined {
  if (hops > MAX_LINK_HOPS) return undefined
  const missing: string[] = []
  let current = path.resolve(target)
  while (true) {
    try {
      return path.join(realpathSync.native(current), ...missing.toReversed())
    } catch {
      const parent = path.dirname(current)
      if (parent === current) return path.resolve(target)
      const link = linkText(current)
      if (link !== undefined) {
        const from = realTarget(parent, hops + 1)
        if (from === undefined) return undefined
        return realTarget(path.join(path.resolve(from, link), ...missing.toReversed()), hops + 1)
      }
      missing.push(path.basename(current))
      current = parent
    }
  }
}

/** The folders a path is judged from: the worktree, when there is one, and the Location's directory. */
export function roots(location: Location.Interface) {
  const worktree = path.resolve(location.project.directory)
  return worktree === path.parse(worktree).root ? [location.directory] : [worktree, location.directory]
}

/**
 * Why a path may not be touched. Inside one of `folders` it is judged relative to it, so that what lies above a
 * project (or a dotfiles project's own `.bashrc`) does not count. The session's working directory is not one of
 * them: after `cd .git` the file `config` is still `.git/config`.
 */
export function refusal(absolute: string, folders: readonly string[], rules: path.PlatformPath = path) {
  const folder = folders.find((item) => FSUtil.contains(item, absolute, rules))
  return SafetyGuards.check("read", [folder === undefined ? absolute : rules.relative(folder, absolute)])?.reason
}

/** `refusal` for a path on this server, which also follows its links. `real` is where it lands. */
export function inspect(absolute: string, folders: readonly string[]) {
  const written = refusal(absolute, folders)
  if (written) return { refusal: written }
  const real = realTarget(absolute)
  if (real === undefined) return { refusal: `refusing to follow a link loop: ${absolute}` }
  if (real === absolute) return { real }
  return { real, refusal: refusal(real, folders.map((item) => realTarget(item) ?? item)) }
}

/** Keeps protected files out of the results of a search below `root`. Searches do not follow links below it. */
export function searchFilter(
  root: string,
  input: { readonly location: Location.Interface; readonly local: boolean; readonly rules: path.PlatformPath },
) {
  const folders = roots(input.location)
  const realRoot = input.local ? (realTarget(root) ?? root) : root
  const realFolders = input.local ? folders.map((item) => realTarget(item) ?? item) : folders
  return (entry: string) =>
    !refusal(input.rules.resolve(root, entry), folders, input.rules) &&
    !refusal(input.rules.resolve(realRoot, entry), realFolders, input.rules)
}
