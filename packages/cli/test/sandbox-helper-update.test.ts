import { expect, test } from "bun:test"
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { installSandboxHelper } from "../src/services/release"

test("replaces the sandbox helper and keeps the running one aside", async () => {
  const from = mkdtempSync(path.join(os.tmpdir(), "yk-helper-from-"))
  const to = mkdtempSync(path.join(os.tmpdir(), "yk-helper-to-"))
  writeFileSync(path.join(from, "yukioshi-sandbox-windows.exe"), "new")
  writeFileSync(path.join(to, "yukioshi-sandbox-windows.exe"), "old")

  await installSandboxHelper(from, to)

  expect(readFileSync(path.join(to, "yukioshi-sandbox-windows.exe"), "utf8")).toBe("new")
  expect(readFileSync(path.join(to, "yukioshi-sandbox-windows.exe.old"), "utf8")).toBe("old")
  // A release without licence files adds none.
  expect(existsSync(path.join(to, "yukioshi-sandbox-windows.LICENSE"))).toBe(false)
})

test("puts the old helper back when the new one cannot be copied", async () => {
  const from = mkdtempSync(path.join(os.tmpdir(), "yk-helper-from-"))
  const to = mkdtempSync(path.join(os.tmpdir(), "yk-helper-to-"))
  writeFileSync(path.join(from, "yukioshi-sandbox-windows.exe"), "new")
  writeFileSync(path.join(to, "yukioshi-sandbox-windows.exe"), "old")

  const failed = installSandboxHelper(from, to, { copyFile: () => Promise.reject(new Error("disk full")) })

  await expect(failed).rejects.toThrow("disk full")
  expect(readFileSync(path.join(to, "yukioshi-sandbox-windows.exe"), "utf8")).toBe("old")
})
