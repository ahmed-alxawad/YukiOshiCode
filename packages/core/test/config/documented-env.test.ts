import { describe, expect, test } from "bun:test"
import { existsSync, readdirSync, readFileSync } from "node:fs"
import path from "node:path"

// Every YUKIOSHI_ variable that docs/configuration.md names must be read by the program, or be listed here with the
// reason it is not read by name. A variable that is only mentioned in a list of names does not count as read.
const packages = path.resolve(import.meta.dir, "../../..")
const configurationDoc = path.resolve(import.meta.dir, "../../../../docs/configuration.md")

const elsewhere: Record<string, string> = {
  YUKIOSHI_TRIGGER_TOKEN: "named by triggers.token_env and read through the config's environment lookup",
  YUKIOSHI_WEBHOOK_SECRET: "read through the {env:...} substitution in config/variable.ts",
}

function sourceText() {
  let text = ""
  for (const name of readdirSync(packages)) {
    const src = path.join(packages, name, "src")
    if (!existsSync(src)) continue
    for (const file of new Bun.Glob("**/*.{ts,tsx}").scanSync({ cwd: src })) {
      if (/\.(test|spec)\./.test(file)) continue
      text += readFileSync(path.join(src, file), "utf8") + "\n"
    }
  }
  return text
}

describe("documented environment variables in the configuration docs", () => {
  test("every variable the docs name is read, or has a stated reason", () => {
    const names = [...new Set(readFileSync(configurationDoc, "utf8").match(/YUKIOSHI_[A-Z0-9_]+/g) ?? [])].sort()
    expect(names.length).toBeGreaterThan(20)
    const source = sourceText()
    const unread = names.filter((name) => !(name in elsewhere) && !source.includes(name))
    expect(unread).toEqual([])
  })

  test("the reasons name a variable the docs actually give", () => {
    const doc = readFileSync(configurationDoc, "utf8")
    expect(Object.keys(elsewhere).filter((name) => !doc.includes(name))).toEqual([])
  })
})
