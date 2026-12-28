// A test names its shell in the inline settings (YUKIOSHI_CONFIG_CONTENT). An untrusted folder may not choose a shell
// that way, so there the setting is dropped and Windows would run PowerShell. The tests mean the user's own choice, so
// it is written where a user writes it: the global settings file. Windows only; elsewhere the tests name no shell.
import fs from "node:fs"
import path from "node:path"

export function userShell(env: Record<string, string>, platform = process.platform) {
  if (platform !== "win32") return
  const shell = (JSON.parse(env.YUKIOSHI_CONFIG_CONTENT || "{}") as { shell?: unknown }).shell
  const file = path.join(env.XDG_CONFIG_HOME!, "yukioshi", "yukioshi.json")
  const current = fs.existsSync(file) ? (JSON.parse(fs.readFileSync(file, "utf8")) as Record<string, unknown>) : {}
  // A test that names no shell runs with the system's default, also after an earlier command of it named one.
  if (shell === undefined && current.shell === undefined) return
  const next = { ...current, shell }
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, JSON.stringify(next))
}
