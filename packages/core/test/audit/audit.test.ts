import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Audit } from "../../src/audit/index"

const global = path.resolve("/tmp/yc-global-config")
const doc = (file: string, info: Record<string, unknown>) => ({ type: "document", path: file, info }) as never
const ghp = "ghp_123456789012345678901234567890123456"

describe("Audit", () => {
  test("is switched on by the global config only", () => {
    expect(
      Audit.enabled(
        [
          doc(path.join(global, "yukioshi.json"), { audit: { enabled: true } }),
          doc(path.join(process.cwd(), "yukioshi.json"), { audit: { enabled: false } }),
        ],
        global,
      ),
    ).toBe(true)
  })

  test("a project file cannot switch the log on", () => {
    expect(Audit.enabled([doc(path.join(process.cwd(), "yukioshi.json"), { audit: { enabled: true } })], global)).toBe(
      false,
    )
  })

  test("off unless the global config says on", () => {
    expect(Audit.enabled([], global)).toBe(false)
  })

  test("summarizes a tool input by its command and masks secrets", () => {
    expect(Audit.summarize({ command: `curl -H "token: ${ghp}" https://example.com` })).not.toContain(ghp)
  })

  test("shortens long text", () => {
    const text = Audit.summarize({ command: "x".repeat(2000) })
    expect(text.length).toBeLessThanOrEqual(501)
  })

  test("writes one JSON line per entry with private permissions", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "yc-audit-"))
    try {
      const now = new Date(2026, 11, 25, 10, 0, 0)
      await Audit.writeEntry(Audit.root(dir), { event: "tool", tool: "shell", input: `echo ${ghp}` }, now)
      await Audit.writeEntry(Audit.root(dir), { event: "tool", tool: "read" }, now)
      const target = Audit.file(now, Audit.root(dir))
      const lines = (await fs.readFile(target, "utf8")).trim().split("\n")
      expect(lines).toHaveLength(2)
      expect(JSON.parse(lines[0]!).input).not.toContain(ghp)
      // Windows has no permission bits: there the access list the file inherits from the user's profile protects it.
      if (process.platform !== "win32") {
        expect((await fs.stat(target)).mode & 0o777).toBe(0o600)
        expect((await fs.stat(Audit.root(dir))).mode & 0o777).toBe(0o700)
      }
    } finally {
      await fs.rm(dir, { recursive: true, force: true })
    }
  })
})
