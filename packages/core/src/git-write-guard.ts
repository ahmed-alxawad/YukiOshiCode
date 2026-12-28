export * as GitWriteGuard from "./git-write-guard"

/**
 * The file tools never write where git runs programs from, whatever the sandbox setting: their edits are
 * often approved in bulk, and a later git run would start the program outside any sandbox.
 */
import * as Sandbox from "@yukioshi/sandbox"
import { Global } from "@yukioshi/util/global"

/** Why a file tool may not write, move or delete this path, or undefined if it may. */
export function refusal(filepath: string) {
  if (!Sandbox.gitRunsFrom(filepath, Global.Path.home)) return undefined
  return `Refused to change ${filepath}: git runs programs named there, so file tools never write it. Ask the user to make this change themselves.`
}
