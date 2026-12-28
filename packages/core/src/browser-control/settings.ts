import type { Entry } from "@yukioshi/schema/config"
import path from "node:path"

/**
 * The `browser_control` setting that the agent's browser tools follow. Read from the user's own files only: a file
 * inside the project may only turn it off. Off by default.
 */
export interface Settings {
  readonly enabled: boolean
  readonly headless: boolean
  readonly executable?: string
  /// Whether the agent may ask to fill a saved sign-in (see sign-in.ts). User files only; off by default.
  readonly signIn: boolean
}

const inside = (file: string, directory: string) => {
  const relative = path.relative(directory, file)
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
}

/**
 * The merged setting. Each user file counts, last one wins per key. A project file (a file inside `directory`) can
 * only set `enabled` to false; its other keys are ignored, so a project cannot point the browser at a program or a
 * profile of its choice.
 */
export function settingsOf(entries: readonly Entry[], directory: string): Settings {
  let enabled = false
  let headless = true
  let executable: string | undefined
  let signIn = false
  let projectOff = false
  for (const entry of entries) {
    if (entry.type !== "document") continue
    const value = entry.info.browser_control
    if (value === undefined) continue
    const project = entry.path !== undefined && inside(entry.path, directory)
    if (project) {
      if (value.enabled === false) projectOff = true
      continue
    }
    if (value.enabled !== undefined) enabled = value.enabled
    if (value.headless !== undefined) headless = value.headless
    if (value.executable !== undefined) executable = value.executable
    if (value.sign_in !== undefined) signIn = value.sign_in
  }
  return { enabled: enabled && !projectOff, headless, executable, signIn }
}
