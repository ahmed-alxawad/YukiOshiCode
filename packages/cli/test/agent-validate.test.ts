import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "fs"
import os from "os"
import path from "path"
import { validateAgents } from "../src/agent/validate"

let root: string
let home: string
let configDir: string
let project: string

const write = (file: string, text: string) => {
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, text)
}

const run = () => validateAgents({ cwd: project, configDir, home })

beforeEach(() => {
  root = mkdtempSync(path.join(os.tmpdir(), "yukioshi-agent-validate-"))
  home = path.join(root, "home")
  configDir = path.join(root, "config")
  project = path.join(root, "work", "repo")
  mkdirSync(project, { recursive: true })
})

afterEach(() => {
  rmSync(root, { recursive: true, force: true })
})

describe("agent validate", () => {
  test("reports nothing for a valid agent file", () => {
    write(
      path.join(project, ".yukioshi", "agent", "review.md"),
      "---\ndescription: Reviews code\n---\nReview the diff.\n",
    )
    const report = run()
    expect(report.files.map((file) => [file.name, file.errors, file.warnings])).toEqual([["review", [], []]])
    expect(report.errors).toBe(0)
  })

  test("reports a rejected file and an ignored field", () => {
    write(path.join(project, ".yukioshi", "agents", "broken.md"), "---\ndescription: ok\nbogus_field: 1\n---\nBody.\n")
    write(
      path.join(project, ".yukioshi", "agents", "claude.md"),
      "---\nname: claude-like\npermissionMode: bypassPermissions\n---\nBody.\n",
    )
    const report = run()
    const broken = report.files.find((file) => file.file.endsWith("broken.md"))
    expect(broken?.warnings.join("\n")).toContain("bogus_field")
    const claudeLike = report.files.find((file) => file.file.endsWith("claude.md"))
    expect(claudeLike?.warnings.join("\n")).toContain("bypassPermissions")
    expect(report.warnings).toBeGreaterThanOrEqual(2)
  })

  test("names the winning file when two files share a name", () => {
    write(path.join(configDir, "agent", "same.md"), "---\ndescription: global\n---\nGlobal.\n")
    write(path.join(project, ".yukioshi", "agent", "same.md"), "---\ndescription: project\n---\nProject.\n")
    const report = run()
    const global = report.files.find((file) => file.file.startsWith(configDir))
    expect(global?.warnings.join("\n")).toContain(
      `duplicate agent name "same"; ${path.join(project, ".yukioshi", "agent", "same.md")} wins`,
    )
  })

  test("does not read Claude folders unless the global config turns them on", () => {
    write(path.join(home, ".claude", "agents", "from-claude.md"), "---\ndescription: claude\n---\nBody.\n")
    write(path.join(project, ".claude", "agents", "project-claude.md"), "---\ndescription: claude\n---\nBody.\n")
    expect(run().files).toEqual([])
    write(path.join(configDir, "yukioshi.json"), JSON.stringify({ agent_sources: ["claude"] }))
    const names = run()
      .files.map((file) => file.name)
      .toSorted()
    expect(names).toEqual(["from-claude", "project-claude"])
  })

  test("Claude fields the loader applies are not reported as unknown", () => {
    write(
      path.join(project, ".yukioshi", "agent", "mapped.md"),
      "---\ndescription: x\ntools: Read, Grep\ndisallowedTools: Bash\npermissionMode: acceptEdits\nmaxTurns: 5\n---\nBody.\n",
    )
    const [file] = run().files
    expect(file?.errors).toEqual([])
    expect(file?.warnings.filter((warning) => warning.includes("unknown frontmatter field"))).toEqual([])
    expect(file?.warnings).toEqual([])
  })

  test("Claude fields the loader does not read are reported", () => {
    write(
      path.join(project, ".yukioshi", "agent", "unread.md"),
      "---\ndescription: x\nallowed-tools: Read\neffort: high\npermissionMode: dontAsk\n---\nBody.\n",
    )
    const warnings = run().files[0]?.warnings ?? []
    expect(warnings).toContain('unknown frontmatter field "allowed-tools"')
    expect(warnings).toContain('unknown frontmatter field "effort"')
    expect(warnings).toContain('permissionMode "dontAsk" is not supported and is ignored')
  })

  test("a Claude tools limit is mapped to permissions, so the file is valid", () => {
    write(path.join(configDir, "yukioshi.json"), JSON.stringify({ agent_sources: ["claude"] }))
    write(path.join(home, ".claude", "agents", "limited.md"), "---\ndescription: x\ntools: Read\n---\nBody.\n")
    const report = run()
    expect(report.files[0]?.errors).toEqual([])
    expect(report.errors).toBe(0)
  })
})
