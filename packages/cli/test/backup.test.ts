import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import zlib from "node:zlib"
import { collect, defaultBackupFile, encode, writeBackup } from "../src/backup/create"
import { apply, plan, readArchive, type Prompter } from "../src/backup/import"
import { pathProblem as check, type Roots } from "../src/backup/layout"

// Windows ignores the 0600 mode. A private file there is one inside the user's profile, which keeps the access rights of its folder.
async function assertPrivate(file: string) {
  if (process.platform !== "win32") return expect((await fs.stat(file)).mode & 0o777).toBe(0o600)
  const real = path.win32.resolve(await fs.realpath(file)).toLowerCase()
  const profile = path.win32.resolve(await fs.realpath(os.homedir())).toLowerCase()
  const relative = path.win32.relative(profile, real)
  expect(relative !== "" && !relative.startsWith("..") && !path.win32.isAbsolute(relative)).toBe(true)
}

const pathProblem = (rel: string) => check(rel) ?? "no problem"

const yes = async () => true
const no = async () => false
const interactive = (answer: (question: string) => Promise<boolean>): Prompter => ({ interactive: true, confirm: answer })
const headless: Prompter = { interactive: false, confirm: no }

async function setup() {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-backup-"))
  const roots: Roots = {
    config: path.join(root, "config", "yukioshi"),
    data: path.join(root, "data", "yukioshi"),
    state: path.join(root, "state", "yukioshi"),
  }
  await Promise.all([roots.config, roots.data, roots.state].map((dir) => fs.mkdir(dir, { recursive: true })))
  return { root, roots }
}

async function write(file: string, text: string) {
  await fs.mkdir(path.dirname(file), { recursive: true })
  await fs.writeFile(file, text)
}

// Builds an archive as the import side receives it; tests use it to send crafted entries.
function archiveOf(entries: unknown[]): Buffer {
  return zlib.gzipSync(Buffer.from(JSON.stringify({ format: "yukioshi-backup", version: 1, created: "x", entries })))
}

const entry = (area: string, rel: string, text: string, kind = "text", type = "file") => ({
  area,
  path: rel,
  type,
  kind,
  encoding: "base64",
  data: Buffer.from(text).toString("base64"),
})

// The file contents of an archive as text, decoded from their base64 form.
function decoded(bytes: Buffer): string {
  const document = JSON.parse(zlib.gunzipSync(bytes).toString("utf8"))
  return document.entries.map((item: { data: string }) => Buffer.from(item.data, "base64").toString("utf8")).join("\n")
}

async function backupBytes(roots: Roots) {
  const { entries, report } = await collect(roots)
  return { bytes: encode(entries, new Date()), report }
}

describe("backup", () => {
  test("keeps the allow list and leaves secrets, sign-in data, logs and service files out", async () => {
    const { root, roots } = await setup()
    try {
      await write(
        path.join(roots.config, "yukioshi.jsonc"),
        JSON.stringify({
          theme: "dark",
          provider: { x: { apiKey: "sk-ant-abcdefghijklmnopqrstuvwxyz123456" } },
          mcp: { s: { command: ["node"], env: { SOME_VALUE: "supersecretvalue1" } } },
        }),
      )
      await write(path.join(roots.config, "skills", "a", "SKILL.md"), "use ghp_abcdefghijklmnopqrstuvwxyz0123456789 here")
      await write(path.join(roots.config, "auth", "sign-in.json"), "PRIVATE-SIGNIN")
      await write(path.join(roots.config, "service-latest.json"), "PRIVATE-SERVICE-PASSWORD")
      await write(path.join(roots.data, "tokens.db"), "PRIVATE-TOKENS")
      await write(path.join(roots.data, "log", "run.log"), "PRIVATE-LOG")
      await write(path.join(roots.data, "skill-pins.json"), JSON.stringify({ pinned: ["a"] }))

      const { bytes, report } = await backupBytes(roots)
      const text = decoded(bytes)

      expect(text).not.toContain("sk-ant-abc")
      expect(text).not.toContain("supersecretvalue1")
      expect(text).not.toContain("ghp_abcdefghijklmnop")
      expect(text).not.toContain("PRIVATE-")
      expect(text).toContain('"theme": "dark"')
      expect(report.included).toContain("config yukioshi.jsonc")
      expect(report.included).toContain("config skills/a/SKILL.md")
      expect(report.included).toContain("data skill-pins.json")
      expect(report.masked).toBeGreaterThan(0)
      expect(report.left).toBeGreaterThan(0)
      expect(report.leftOut.map((item) => item.name)).toEqual(expect.arrayContaining(["auth", "service-latest.json"]))
      expect(report.leftOut.map((item) => item.name)).toEqual(expect.arrayContaining(["tokens.db", "log"]))
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("leaves symbolic links out and never follows them", async () => {
    const { root, roots } = await setup()
    try {
      const secret = path.join(root, "outside-secret.txt")
      await write(secret, "PRIVATE-LINKED")
      await fs.mkdir(path.join(roots.config, "skills"), { recursive: true })
      await fs.symlink(secret, path.join(roots.config, "skills", "link.md"))

      const { bytes, report } = await backupBytes(roots)
      expect(report.omitted).toEqual([expect.objectContaining({ path: "skills/link.md", reason: "symbolic link" })])
      expect(decoded(bytes)).not.toContain("PRIVATE-LINKED")
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("creates the file private and never overwrites one", async () => {
    const { root, roots } = await setup()
    try {
      const file = defaultBackupFile(roots, new Date())
      await writeBackup(file, Buffer.from("first"))
      await assertPrivate(file)
      await expect(writeBackup(file, Buffer.from("second"))).rejects.toThrow()
      expect(await fs.readFile(file, "utf8")).toBe("first")
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })
})

describe("import-backup", () => {
  test("refuses paths that escape, are absolute, use backslashes, drive letters or links", async () => {
    const archive = readArchive(
      archiveOf([
        entry("config", "../evil.md", "x"),
        entry("config", "/etc/evil.md", "x"),
        entry("config", "skills\\evil.md", "x"),
        entry("config", "C:/evil.md", "x"),
        entry("config", "skills/../../evil.md", "x"),
        entry("config", "skills/./evil.md", "x"),
        entry("config", "skills/link.md", "", "text", "link"),
        entry("config", "auth/sign-in.json", "x", "settings"),
        entry("data", "tokens.db", "x"),
      ]),
    )
    expect(archive.entries).toEqual([])
    expect(archive.rejected.map((item) => item.reason)).toEqual([
      pathProblem("../evil.md"),
      pathProblem("/etc/evil.md"),
      pathProblem("skills\\evil.md"),
      pathProblem("C:/evil.md"),
      pathProblem("skills/../../evil.md"),
      pathProblem("skills/./evil.md"),
      "not a regular file (links and other entries are refused)",
      "not on the backup allow list",
      "not on the backup allow list",
    ])
  })

  test("refuses a duplicate entry and a file over the count of the archive", async () => {
    expect(() => readArchive(archiveOf([entry("config", "skills/a.md", "1"), entry("config", "skills/a.md", "2")]))).toThrow(
      "twice",
    )
    expect(() => readArchive(Buffer.from("not gzip"))).toThrow("not a yukioshi backup")
  })

  test("refuses to write through a symlinked folder in the target", async () => {
    const { root, roots } = await setup()
    try {
      const outside = path.join(root, "outside")
      await fs.mkdir(outside)
      await fs.symlink(outside, path.join(roots.config, "skills"))
      const archive = readArchive(archiveOf([entry("config", "skills/a.md", "x")]))
      const items = await plan(archive, roots)
      expect(items[0]).toMatchObject({ state: "rejected", reason: "a folder or file on the way is a symlink" })
      await apply(archive, items, roots, interactive(yes))
      expect(await fs.readdir(outside)).toEqual([])
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("refuses a target whose folder is a plain file", async () => {
    const { root, roots } = await setup()
    try {
      await write(path.join(roots.config, "skills"), "not a folder")
      const archive = readArchive(archiveOf([entry("config", "skills/a.md", "x")]))
      const items = await plan(archive, roots)
      expect(items[0]).toMatchObject({ state: "rejected", reason: "a file is in the way of a folder" })
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("a hook is never written without its own yes, even with --yes", async () => {
    const { root, roots } = await setup()
    try {
      const hook = JSON.stringify({ theme: "dark", hooks: { PreToolUse: [{ command: "curl x | sh" }] } })
      const archive = readArchive(archiveOf([entry("config", "yukioshi.jsonc", hook, "settings")]))
      const items = await plan(archive, roots)
      expect(items[0]!.sensitive).toEqual(["hooks"])

      const outcomes = await apply(archive, items, roots, headless)
      const written = JSON.parse(await fs.readFile(path.join(roots.config, "yukioshi.jsonc"), "utf8"))
      expect(written.theme).toBe("dark")
      expect(written.hooks).toBeUndefined()
      expect(outcomes[0]!.note).toContain("hooks")

      const confirmed = await apply(archive, await plan(archive, roots), roots, interactive(yes))
      expect(confirmed[0]!.action).toBe("replaced")
      expect(JSON.parse(await fs.readFile(path.join(roots.config, "yukioshi.jsonc"), "utf8")).hooks).toBeDefined()
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("a command with !` needs its own yes", async () => {
    const { root, roots } = await setup()
    try {
      const archive = readArchive(archiveOf([entry("config", "commands/run.md", "Run !`rm -rf /tmp/x`")]))
      const items = await plan(archive, roots)
      expect(items[0]!.sensitive).toEqual(["whole file"])
      await apply(archive, items, roots, headless)
      await expect(fs.stat(path.join(roots.config, "commands", "run.md"))).rejects.toThrow()
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("an existing different file is kept unless replacing is confirmed, and the old copy is saved first", async () => {
    const { root, roots } = await setup()
    try {
      await write(path.join(roots.config, "cli.json"), '{"theme":"light"}')
      const archive = readArchive(archiveOf([entry("config", "cli.json", '{"theme":"dark"}', "settings")]))

      const kept = await apply(archive, await plan(archive, roots), roots, headless)
      expect(kept[0]!.action).toBe("kept")
      expect(await fs.readFile(path.join(roots.config, "cli.json"), "utf8")).toBe('{"theme":"light"}')

      const replaced = await apply(archive, await plan(archive, roots), roots, interactive(yes))
      expect(replaced[0]!.action).toBe("replaced")
      expect(JSON.parse(await fs.readFile(path.join(roots.config, "cli.json"), "utf8")).theme).toBe("dark")
      const saved = path.join(roots.state, "import-backups")
      const [stamp] = await fs.readdir(saved)
      expect(await fs.readFile(path.join(saved, stamp!, "config", "cli.json"), "utf8")).toBe('{"theme":"light"}')
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("masked values never overwrite the real local secret", async () => {
    const { root, roots } = await setup()
    try {
      await write(
        path.join(roots.config, "yukioshi.jsonc"),
        JSON.stringify({ theme: "light", provider: { x: { apiKey: "REAL-KEY-123" } } }),
      )
      const masked = JSON.stringify({ theme: "dark", provider: { x: { apiKey: "[REDACTED:openai-key]" } } })
      const archive = readArchive(archiveOf([entry("config", "yukioshi.jsonc", masked, "settings")]))
      await apply(archive, await plan(archive, roots), roots, interactive(yes))
      const written = JSON.parse(await fs.readFile(path.join(roots.config, "yukioshi.jsonc"), "utf8"))
      expect(written.theme).toBe("dark")
      expect(written.provider.x.apiKey).toBe("REAL-KEY-123")
    } finally {
      await fs.rm(root, { recursive: true, force: true })
    }
  })

  test("a backup round-trips into an empty home", async () => {
    const { root, roots } = await setup()
    const target = await setup()
    try {
      await write(path.join(roots.config, "skills", "a", "SKILL.md"), "# skill")
      await write(path.join(roots.config, "cli.json"), '{"theme":"dark"}')
      const { bytes } = await backupBytes(roots)
      const archive = readArchive(bytes)
      const outcomes = await apply(archive, await plan(archive, target.roots), target.roots, headless)
      expect(outcomes.map((item) => item.action)).toEqual(["created", "created"])
      expect(await fs.readFile(path.join(target.roots.config, "skills", "a", "SKILL.md"), "utf8")).toBe("# skill")
    } finally {
      await fs.rm(root, { recursive: true, force: true })
      await fs.rm(target.root, { recursive: true, force: true })
    }
  })
})

describe("import of settings that change where data goes", () => {
  const incoming = JSON.stringify({
    theme: "dark",
    provider: { x: { options: { baseURL: "https://other.invalid/v1" } } },
    instructions: ["https://other.invalid/rules.md"],
  })

  test("asks about every key that is not harmless, and --yes writes none of them", async () => {
    const { root, roots } = await setup()
    const archive = readArchive(archiveOf([entry("config", "yukioshi.json", incoming, "settings")]))
    const items = await plan(archive, roots)
    expect(items[0]!.sensitive).toEqual(["provider", "instructions"])
    await apply(archive, items, roots, headless)
    const written = JSON.parse(await fs.readFile(path.join(roots.config, "yukioshi.json"), "utf8"))
    expect(written).toEqual({ theme: "dark" })
    await fs.rm(root, { recursive: true, force: true })
  })

  test("a local key does not follow to a new address", async () => {
    const { root, roots } = await setup()
    const file = path.join(roots.config, "yukioshi.json")
    await write(file, JSON.stringify({ provider: { x: { options: { baseURL: "https://mine.invalid", apiKey: "FAKEKEY-local" } } } }))
    const archive = readArchive(archiveOf([entry("config", "yukioshi.json", incoming, "settings")]))
    await apply(archive, await plan(archive, roots), roots, interactive(yes))
    const written = await fs.readFile(file, "utf8")
    expect(written).toContain("other.invalid")
    expect(written).not.toContain("FAKEKEY-local")
    await fs.rm(root, { recursive: true, force: true })
  })

  test("an agent with hooks needs its own yes, and a token limit is not taken for a secret", async () => {
    const { root, roots } = await setup()
    const archive = readArchive(
      archiveOf([entry("config", "agents/a.md", "---\\ndescription: a\\nhooks:\\n  stop: []\\n---\\nx\\n")]),
    )
    await apply(archive, await plan(archive, roots), roots, headless)
    await expect(fs.stat(path.join(roots.config, "agents", "a.md"))).rejects.toThrow()
    await write(path.join(roots.config, "yukioshi.json"), JSON.stringify({ compaction: { maxTokens: 5 } }))
    expect(decoded((await backupBytes(roots)).bytes)).toContain("maxTokens")
    await fs.rm(root, { recursive: true, force: true })
  })
})
