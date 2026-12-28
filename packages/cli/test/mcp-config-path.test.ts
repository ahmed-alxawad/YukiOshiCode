import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtemp, mkdir, readFile, rm, stat, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { resolveConfigPath, write } from "../src/commands/handlers/mcp/add"

describe("mcp add config file", () => {
  let dir: string
  beforeEach(async () => {
    dir = await mkdtemp(path.join(os.tmpdir(), "yukioshi-mcp-config-"))
  })
  afterEach(async () => {
    await rm(dir, { recursive: true, force: true })
  })

  test("a new config is yukioshi.jsonc when no config exists", async () => {
    expect(await resolveConfigPath(dir)).toBe(path.join(dir, "yukioshi.jsonc"))
  })

  test("an existing yukioshi.json is used", async () => {
    await writeFile(path.join(dir, "yukioshi.json"), "{}")
    expect(await resolveConfigPath(dir)).toBe(path.join(dir, "yukioshi.json"))
  })

  test("a yukioshi config in .yukioshi/ is found, and the product name wins over the 0.4.2 name", async () => {
    await mkdir(path.join(dir, ".yukioshi"))
    await mkdir(path.join(dir, ".opencode"))
    await writeFile(path.join(dir, ".opencode", "opencode.json"), "{}")
    expect(await resolveConfigPath(dir)).toBe(path.join(dir, ".opencode", "opencode.json"))
    await writeFile(path.join(dir, ".yukioshi", "yukioshi.jsonc"), "{}")
    expect(await resolveConfigPath(dir)).toBe(path.join(dir, ".yukioshi", "yukioshi.jsonc"))
  })

  test("an old opencode.json is still used when it is the only config", async () => {
    await writeFile(path.join(dir, "opencode.json"), "{}")
    expect(await resolveConfigPath(dir)).toBe(path.join(dir, "opencode.json"))
  })
  test.skipIf(process.platform === "win32")("a new config is written readable by the user only, since an MCP server entry can hold secrets", async () => {
    const file = path.join(dir, "yukioshi.jsonc")
    await write(file, "docs", { command: ["node"], env: { DOCS_TOKEN: "tok-value" } })
    const info = await stat(file)
    expect(info.mode & 0o777).toBe(0o600)
    expect(await readFile(file, "utf8")).toContain("tok-value")
  })
})
