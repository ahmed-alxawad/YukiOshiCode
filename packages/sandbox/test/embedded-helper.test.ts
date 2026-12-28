import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { setEmbeddedHelper, unpacking } from "../src/embedded-helper"
import { installedHelper } from "../src/windows"

const bytes = "command sandbox helper"
const sha256 = createHash("sha256").update(bytes).digest("hex")
let folder: string
let file: string

beforeEach(() => {
  folder = mkdtempSync(path.join(os.tmpdir(), "yukioshi-helper-"))
  file = path.join(folder, "embedded")
  writeFileSync(file, bytes)
})

afterEach(() => {
  setEmbeddedHelper(null, folder)
  rmSync(folder, { recursive: true, force: true })
})

describe("the embedded command sandbox helper", () => {
  test("is unpacked under its own name, replaces a damaged copy and drops older ones", () => {
    const bin = path.join(folder, "bin")
    const helper = unpacking({ file, sha256 }, bin)
    expect(path.basename(helper.path)).not.toBe("yukioshi-sandbox-windows.exe")
    expect(helper.intact()).toBe(false)
    helper.install()
    writeFileSync(path.join(bin, "yukioshi-command-sandbox-1111111111111111.exe"), "old release")
    writeFileSync(helper.path, "damaged")
    helper.install()
    expect(readFileSync(helper.path, "utf8")).toBe(bytes)
    expect(readdirSync(bin)).toEqual([path.basename(helper.path)])
  })

  test("writes nothing that does not match the checksum", () => {
    writeFileSync(file, "tampered")
    const helper = unpacking({ file, sha256 }, path.join(folder, "bin"))
    expect(() => helper.install()).toThrow("checksum")
    expect(existsSync(helper.path)).toBe(false)
  })

  test("comes after the named helper and the one beside the program, and asking unpacks nothing", () => {
    setEmbeddedHelper({ file, sha256 }, folder)
    const program = path.join(folder, "yukioshi.exe")
    const beside = path.join(folder, "yukioshi-sandbox-windows.exe")
    expect(installedHelper({ YUKIOSHI_SANDBOX_WINDOWS_PATH: "named" }, program)).toBe("named")
    expect(installedHelper({}, program)).toContain("yukioshi-command-sandbox-")
    expect(existsSync(path.join(folder, "sandbox-helper"))).toBe(false)
    writeFileSync(beside, "installed")
    expect(installedHelper({}, program)).toBe(beside)
  })
})
