// What a backup holds, as an allow list. Anything not named here stays out: sign-in data, tokens, keys, the service
// registration and password, sockets, logs, caches, plugins and symlinks.
import path from "node:path"

export type Area = "config" | "data"
export type Kind = "settings" | "text" | "binary"

export interface Roots {
  config: string
  data: string
  state: string
}

export const FORMAT = "yukioshi-backup"
export const VERSION = 1
export const MAX_FILES = 2000
export const MAX_FILE_BYTES = 1024 * 1024
export const MAX_TOTAL_BYTES = 32 * 1024 * 1024
export const MAX_ARCHIVE_BYTES = 64 * 1024 * 1024

// Top-level settings files in the config folder (JSON or JSONC).
export const CONFIG_SETTINGS = ["yukioshi.jsonc", "yukioshi.json", "opencode.jsonc", "opencode.json", "cli.json"]
// Folders in the config folder whose files are copied (regular files only).
export const CONFIG_FOLDERS = ["skills", "commands", "agents"]
// Files in the data folder that are the user's own choices and safe to move.
export const DATA_FILES = ["skill-pins.json"]

export function allowed(area: Area, rel: string): boolean {
  if (area === "data") return DATA_FILES.includes(rel)
  if (CONFIG_SETTINGS.includes(rel)) return true
  const [top] = rel.split("/")
  return rel.includes("/") && CONFIG_FOLDERS.includes(top!)
}

// JSON settings files are masked and checked; everything else is copied as text or bytes.
export function isSettingsFile(area: Area, rel: string): boolean {
  return area === "config" ? CONFIG_SETTINGS.includes(rel) : DATA_FILES.includes(rel)
}

// Returns why a relative path from an archive is refused, or undefined when it is a plain relative path.
export function pathProblem(rel: unknown): string | undefined {
  if (typeof rel !== "string" || rel.length === 0 || rel.length > 512) return "path is missing or too long"
  if (/[\u0000-\u001f\u007f]/.test(rel)) return "path has control characters"
  if (rel.includes("\\")) return "path has a backslash"
  if (rel.startsWith("/")) return "absolute path"
  if (/^[A-Za-z]:/.test(rel) || rel.includes(":")) return "drive letter or colon in path"
  const parts = rel.split("/")
  if (parts.some((part) => part === "" || part === "." || part === "..")) return "path has an empty, '.' or '..' part"
  return undefined
}

export function rootOf(roots: Roots, area: Area): string {
  return area === "config" ? roots.config : roots.data
}

// Checks that target stays inside its root and that no folder or file on the way is a symlink.
export async function targetProblem(
  lstat: (file: string) => Promise<{ isSymbolicLink(): boolean; isDirectory(): boolean } | undefined>,
  root: string,
  rel: string,
): Promise<string | undefined> {
  const relative = path.relative(root, path.join(root, rel))
  if (relative === "" || relative.startsWith("..") || path.isAbsolute(relative)) return "path escapes the folder"
  let current = root
  const parts = rel.split("/")
  for (const [index, part] of parts.entries()) {
    current = path.join(current, part)
    const info = await lstat(current)
    if (!info) return undefined
    if (info.isSymbolicLink()) return "a folder or file on the way is a symlink"
    if (index < parts.length - 1 && !info.isDirectory()) return "a file is in the way of a folder"
  }
  return undefined
}
