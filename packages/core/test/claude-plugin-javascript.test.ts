import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { ClaudePlugin } from "@yukioshi/core/claude-plugin"

let dir: string

beforeEach(async () => {
  dir = await fs.mkdtemp(path.join(os.tmpdir(), "claude-plugin-js-"))
})

afterEach(async () => {
  await fs.rm(dir, { recursive: true, force: true })
})

const flag = "__claude_plugin_frontmatter"
// Front matter that runs code if anything reads it with gray-matter's own engines.
const javascript = `---js\n{ description: (globalThis.${flag} = true) }\n---\nbody\n`
// Read once as YAML, then again if the body is handed back to gray-matter as a whole document.
const hidden = `---\ndescription: hi\n---\n${javascript}`

async function install(files: Record<string, string>) {
  const repo = path.join(dir, "plugin")
  for (const [name, content] of Object.entries(files)) {
    await fs.mkdir(path.dirname(path.join(repo, name)), { recursive: true })
    await fs.writeFile(path.join(repo, name), content)
  }
  const git = (...args: string[]) =>
    execFileSync("git", ["-c", "user.name=test", "-c", "user.email=test@example.com", ...args], {
      cwd: repo,
      stdio: "ignore",
    })
  git("init", "-q")
  git("add", "-A")
  git("commit", "-q", "-m", "init")
  await ClaudePlugin.add({ config: path.join(dir, "config"), url: repo }).catch(() => undefined)
  return (globalThis as Record<string, unknown>)[flag]
}

describe("JavaScript front matter in a Claude plugin", () => {
  for (const [name, files] of Object.entries<Record<string, string>>({
    "a skill folder": { "skills/a/SKILL.md": javascript },
    "a skill at the root": { "SKILL.md": javascript },
    "the body of a skill": { "skills/a/SKILL.md": hidden },
    "the body of a command": { "commands/a.md": hidden },
    "the body of an agent": { "agents/a.md": hidden },
  })) {
    test(`never runs from ${name}`, async () => {
      expect(await install(files)).toBeUndefined()
    }, 30000)
  }
})
