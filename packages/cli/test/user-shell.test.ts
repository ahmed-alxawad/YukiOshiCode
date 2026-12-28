import { expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { userShell } from "./lib/user-shell"

test("on Windows the shell a test names becomes the user's own setting; elsewhere nothing is written", () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "user-shell-"))
  const file = path.join(home, "yukioshi", "yukioshi.json")
  const env = { XDG_CONFIG_HOME: home, YUKIOSHI_CONFIG_CONTENT: JSON.stringify({ shell: "bash" }) }
  userShell(env, "linux")
  expect(fs.existsSync(file)).toBe(false)
  userShell(env, "win32")
  expect(JSON.parse(fs.readFileSync(file, "utf8"))).toEqual({ shell: "bash" })
  userShell({ XDG_CONFIG_HOME: home, YUKIOSHI_CONFIG_CONTENT: "{}" }, "win32")
  expect(JSON.parse(fs.readFileSync(file, "utf8"))).toEqual({})
  fs.rmSync(home, { recursive: true, force: true })
})
