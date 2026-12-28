import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { chmod, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { findProgram } from "../../src/tool/plugin/browser-control"
import { installBrowser } from "../../src/browser-control/program"

let folder: string
const bytes = new TextEncoder().encode("browser program")
const digest = createHash("sha256").update(bytes).digest("hex")

beforeEach(async () => {
  folder = await mkdtemp(path.join(tmpdir(), "yukioshi-browser-program-"))
})

afterEach(async () => {
  await rm(folder, { recursive: true, force: true })
})

describe("installBrowser", () => {
  test("unpacks the embedded program into a private folder under the data folder", async () => {
    const file = path.join(folder, "embedded")
    await writeFile(file, bytes)
    const target = await installBrowser(path.join(folder, "data"), { file, sha256: digest, version: "0.0.0" })
    expect(target.startsWith(path.join(folder, "data", "browser", "bin") + path.sep)).toBe(true)
    expect(await readFile(target)).toEqual(Buffer.from(bytes))
  })

  test("replaces a damaged copy before it is used", async () => {
    const file = path.join(folder, "embedded")
    await writeFile(file, bytes)
    const embedded = { file, sha256: digest, version: "0.0.0" }
    const target = await installBrowser(path.join(folder, "data"), embedded)
    await writeFile(target, "damaged")
    expect(await readFile(await installBrowser(path.join(folder, "data"), embedded))).toEqual(Buffer.from(bytes))
  })

  test("refuses a program that does not match its checksum", async () => {
    const file = path.join(folder, "embedded")
    await writeFile(file, "tampered")
    await expect(installBrowser(path.join(folder, "data"), { file, sha256: digest, version: "0.0.0" })).rejects.toThrow(/checksum/)
  })
})

describe("findProgram order", () => {
  test("the explicit program comes first, then the embedded copy, and PATH is not searched when a copy is embedded", () => {
    const explicit = path.join(folder, "explicit")
    return writeFile(explicit, "x").then(() => chmod(explicit, 0o755)).then(() => {
      expect(findProgram({ YUKIOSHI_BROWSER: explicit, PATH: "" }, { path: "/embedded" })).toBe(explicit)
      expect(findProgram({ PATH: "" }, { path: "/embedded" })).toBe("/embedded")
      expect(findProgram({ PATH: "" }, { path: undefined })).toBeUndefined()
    })
  })
})
