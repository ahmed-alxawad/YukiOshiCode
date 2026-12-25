import { expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { dropExcluded } from "./exclude.mjs"

const lists = JSON.parse(fs.readFileSync(path.join(import.meta.dir, "paths.json"), "utf8"))

test("every future import leaves out the Google sign-in files", () => {
  expect(Object.keys(lists.exclude)).toEqual([
    "packages/core/src/plugin/provider/google-ai-plan.ts",
    "packages/core/test/plugin/provider-google-ai-plan.test.ts",
    "packages/ui/src/assets/icons/provider/google-ai-plan.svg",
  ])
})

test("dropping excluded files leaves the Gemini API-key provider in place", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "exclude-"))
  try {
    const kept = "packages/ai/src/providers/google.ts" // the Gemini API-key provider
    for (const file of [...Object.keys(lists.exclude), kept]) {
      fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true })
      fs.writeFileSync(path.join(dir, file), "export {}\n")
    }
    dropExcluded(dir, lists.exclude)
    for (const file of Object.keys(lists.exclude)) expect(fs.existsSync(path.join(dir, file))).toBe(false)
    expect(fs.existsSync(path.join(dir, kept))).toBe(true)
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})

test("a file that is already absent is not an error", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "exclude-"))
  try {
    expect(() => dropExcluded(dir, lists.exclude)).not.toThrow()
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
})
