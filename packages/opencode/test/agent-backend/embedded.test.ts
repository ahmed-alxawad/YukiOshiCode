import { describe, expect, test } from "bun:test"
import fs from "fs/promises"
import os from "os"
import path from "path"
import { extractBackend, type EmbeddedBackend } from "../../src/agent-backend/embedded"

const withFolder = async (run: (folder: string) => Promise<void>) => {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-agentd-test-"))
  try {
    await run(folder)
  } finally {
    await fs.rm(folder, { recursive: true, force: true })
  }
}

const embed = async (folder: string, bytes: string): Promise<EmbeddedBackend> => {
  const file = path.join(folder, "embedded")
  await fs.writeFile(file, bytes)
  const sha256 = new Bun.CryptoHasher("sha256").update(bytes).digest("hex")
  return { file, sha256, version: "0.1.0" }
}

describe("extractBackend", () => {
  test("copies the program to the data folder and makes it executable", async () => {
    await withFolder(async (folder) => {
      const embedded = await embed(folder, "fake backend")
      const target = await extractBackend(embedded, path.join(folder, "data"))

      expect(target.startsWith(path.join(folder, "data", "agents", "bin"))).toBe(true)
      expect(await fs.readFile(target, "utf8")).toBe("fake backend")
      if (process.platform !== "win32") {
        expect((await fs.stat(target)).mode & 0o777).toBe(0o755)
      }
    })
  })

  test("replaces a damaged copy with the embedded bytes", async () => {
    await withFolder(async (folder) => {
      const embedded = await embed(folder, "fake backend")
      const data = path.join(folder, "data")
      const target = await extractBackend(embedded, data)
      await fs.writeFile(target, "damaged")

      expect(await extractBackend(embedded, data)).toBe(target)
      expect(await fs.readFile(target, "utf8")).toBe("fake backend")
    })
  })

  test("refuses an embedded program whose checksum does not match", async () => {
    await withFolder(async (folder) => {
      const embedded = await embed(folder, "fake backend")
      const broken = { ...embedded, sha256: "0".repeat(64) }

      await expect(extractBackend(broken, path.join(folder, "data"))).rejects.toThrow("does not match its checksum")
    })
  })
})
