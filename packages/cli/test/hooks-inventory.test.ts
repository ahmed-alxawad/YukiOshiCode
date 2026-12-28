import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { formatInventory, inventory, maskUrl } from "../src/hooks/inventory"

describe("yukioshi hooks list", () => {
  test("shows project hooks as not active until the project is trusted, and masks secrets", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "hooks-list-")))
    const globalDir = path.join(base, "global")
    const project = path.join(base, "project")
    try {
      await fs.mkdir(globalDir, { recursive: true })
      await fs.mkdir(project, { recursive: true })
      await fs.writeFile(
        path.join(globalDir, "yukioshi.json"),
        JSON.stringify({
          hooks: {
            preToolUse: [{ command: "echo token=sk-live-123 && run-check", matcher: "bash" }],
            sessionStart: [{ type: "http", url: "https://user:pw@hooks.example.com/in?key=abc", headers: { "X-Key": "abc" } }],
          },
        }),
      )
      await fs.writeFile(
        path.join(project, "opencode.jsonc"),
        // Comments and trailing commas are allowed in JSONC.
        '{\n  // project hook\n  "hooks": { "stop": [{ "command": "make test", },] }\n}',
      )
      const result = await inventory({
        globalDirs: [globalDir],
        projectDirs: [project],
        projectStatus: "untrusted",
      })
      expect(result.rows.map((row) => [row.event, row.scope, row.active])).toEqual([
        ["preToolUse", "global", true],
        ["sessionStart", "global", true],
        ["stop", "project", false],
      ])
      expect(result.rows[2]!.reason).toContain("not trusted")
      const text = formatInventory(result).join("\n")
      expect(text).not.toContain("sk-live-123")
      expect(text).not.toContain("abc")
      expect(text).not.toContain("user:pw")
      expect(text).toContain("https://hooks.example.com/in?(hidden)")
      expect(text).toContain("3 hook(s): 2 active, 1 not active. No hook was run.")

      const trusted = await inventory({ globalDirs: [globalDir], projectDirs: [project], projectStatus: "trusted" })
      expect(trusted.rows.every((row) => row.active)).toBe(true)
      const changed = await inventory({ globalDirs: [globalDir], projectDirs: [project], projectStatus: "changed" })
      expect(changed.rows[2]!.reason).toContain("changed since")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("reports unparsable files and unknown events without failing", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "hooks-bad-")))
    try {
      await fs.writeFile(path.join(base, "yukioshi.json"), "{ not json")
      const bad = await inventory({ globalDirs: [base], projectDirs: [], projectStatus: "untrusted" })
      expect(bad.rows).toEqual([])
      expect(bad.warnings[0]).toContain("could not parse")
      expect(formatInventory(bad).at(-1)).toBe("No hooks configured.")
      await fs.writeFile(path.join(base, "yukioshi.json"), JSON.stringify({ hooks: { nope: [{ command: "x" }] } }))
      const unknown = await inventory({ globalDirs: [base], projectDirs: [], projectStatus: "untrusted" })
      expect(unknown.warnings[0]).toContain('unknown hook event "nope"')
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("maskUrl keeps only scheme, host and path", () => {
    expect(maskUrl("https://a:b@host.test:8443/x?token=1")).toBe("https://host.test:8443/x?(hidden)")
    expect(maskUrl("not a url")).toBe("(invalid URL)")
  })
})
