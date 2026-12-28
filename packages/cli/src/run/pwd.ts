import { realpathSync } from "node:fs"

/**
 * The folder a run starts in. A shell that reached the folder through a link sets PWD to the link; that is kept when it
 * names the same directory as the process cwd. A stale or unusable PWD (from a parent process) loses to the cwd.
 */
export function trustedPwd(pwd: string | undefined, cwd: string) {
  if (!pwd) return cwd
  try {
    return realpathSync.native(pwd) === realpathSync.native(cwd) ? pwd : cwd
  } catch {
    return cwd
  }
}
