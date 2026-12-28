import { mkdir, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { expect, test } from "bun:test"
import { importSdk, missingMessage, needsAdding, userFolder } from "../../../../../src/plugin/provider/claude-agent/claude/sdk"

test("an SDK that the user added is the one that is loaded", async () => {
  const folder = path.join(userFolder(), "node_modules", "@anthropic-ai", "claude-agent-sdk")
  await mkdir(folder, { recursive: true })
  await writeFile(path.join(folder, "sdk.mjs"), "export const added = true\n")
  try {
    expect((await importSdk()) as unknown as { added: boolean }).toMatchObject({ added: true })
  } finally {
    await rm(userFolder(), { recursive: true, force: true })
  }
})

test("the message says how to add it", () => {
  expect(missingMessage()).toContain(`npm install --prefix "${userFolder()}" @anthropic-ai/claude-agent-sdk@`)
})

test("a source checkout has the SDK already", () => {
  expect(needsAdding()).toBe(false)
})
