import fs from "node:fs"
import os from "node:os"
import path from "node:path"

// Windows ignores the 0600 mode of a file. A secret file inside the user's profile keeps the protection of its folder,
// which is enough. A secret file written outside the profile (a project config, or a config or data folder moved with an
// environment variable) has no such protection. No helper in this repository sets file ACLs for it yet, so there we warn.

const warned = new Set<string>()

/** The path with its short names (RUNNER~1) and links spelled out, as far as it exists. */
function spelledOut(target: string): string {
  try {
    return fs.realpathSync.native(target)
  } catch {
    const parent = path.win32.dirname(target)
    return parent === target ? target : path.win32.join(spelledOut(parent), path.win32.basename(target))
  }
}

/** Warns once per file and process, on Windows only, when a secret file is written outside the user's profile. */
export function warnSecretOutsideProfile(
  file: string,
  options: { platform?: NodeJS.Platform; home?: string; write?: (text: string) => void; real?: (target: string) => string } = {},
): boolean {
  if ((options.platform ?? process.platform) !== "win32") return false
  const target = path.win32.resolve(file)
  const profile = path.win32.resolve(options.home ?? os.homedir())
  const real = options.real ?? (process.platform === "win32" ? spelledOut : (value: string) => value)
  const relative = path.win32.relative(real(profile), real(target))
  const inside = relative === "" || (!path.win32.isAbsolute(relative) && relative.split(path.win32.sep)[0] !== "..")
  if (inside) return false
  const key = target.toLowerCase()
  if (warned.has(key)) return false
  warned.add(key)
  const write = options.write ?? ((text: string) => process.stderr.write(text))
  write(
    `warning: ${target} holds secrets and is outside your Windows user profile. ` +
      "Windows ignores the 0600 mode there, so other local users may read it. " +
      "Move it into your profile, or restrict it to your account, SYSTEM and Administrators with icacls.\n",
  )
  return true
}
