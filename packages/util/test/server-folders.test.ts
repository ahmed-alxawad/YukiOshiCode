import { expect, test } from "bun:test"
import path from "node:path"

test("an empty YUKIOSHI_CONFIG_DIR does not hide the working directory", async () => {
  const before = process.env.YUKIOSHI_CONFIG_DIR
  process.env.YUKIOSHI_CONFIG_DIR = ""
  try {
    const { serverFolders } = await import("../src/global.js")
    const folders: string[] = serverFolders()
    expect(folders).not.toContain(path.resolve(""))
    expect(folders.every((dir: string) => path.isAbsolute(dir) && dir !== "")).toBe(true)
  } finally {
    if (before === undefined) delete process.env.YUKIOSHI_CONFIG_DIR
    else process.env.YUKIOSHI_CONFIG_DIR = before
  }
})
