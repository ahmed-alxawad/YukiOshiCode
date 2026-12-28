import { describe, expect, test } from "bun:test"
import path from "node:path"
import { Document, Info } from "@yukioshi/schema/config"
import { AbsolutePath } from "@yukioshi/schema/schema"
import { autoUpdateEnabled, interactiveProcess } from "@yukioshi/core/plugin/update"

// Full paths, with a drive letter on Windows, as the config loader passes them.
const global = path.resolve(path.sep, "home", "user", ".config", "yukioshi")
const doc = (file: string | undefined, autoupdate: boolean | undefined) =>
  new Document({
    type: "document",
    ...(file ? { path: AbsolutePath.make(file) } : {}),
    info: new Info({ plugin_autoupdate: autoupdate }),
  })

describe("plugin_autoupdate", () => {
  test("is off when no document sets it", () => {
    expect(autoUpdateEnabled([], global)).toBe(false)
    expect(autoUpdateEnabled([doc(path.join(global, "yukioshi.json"), undefined)], global)).toBe(false)
  })

  test("is on when the user's global config sets it", () => {
    expect(autoUpdateEnabled([doc(path.join(global, "yukioshi.json"), true)], global)).toBe(true)
  })

  test("a project document cannot switch it on, even when it is the last one", () => {
    const project = path.resolve(path.sep, "work", "repo", "yukioshi.json")
    expect(autoUpdateEnabled([doc(project, true)], global)).toBe(false)
    expect(autoUpdateEnabled([doc(path.join(global, "yukioshi.json"), true), doc(project, true)], global)).toBe(true)
    expect(autoUpdateEnabled([doc(path.join(global, "yukioshi.json"), true), doc(project, false)], global)).toBe(true)
  })

  test("a document without a path is not the user's global config", () => {
    expect(autoUpdateEnabled([doc(undefined, true)], global)).toBe(false)
  })
})

describe("interactiveProcess", () => {
  test("needs a terminal on stdin", () => {
    expect(interactiveProcess({ stdinIsTTY: true, env: {} })).toBe(true)
    expect(interactiveProcess({ stdinIsTTY: false, env: {} })).toBe(false)
  })

  test("a non-interactive run is never interactive, even with a terminal", () => {
    expect(interactiveProcess({ stdinIsTTY: true, env: { YUKIOSHI_NONINTERACTIVE: "1" } })).toBe(false)
    expect(interactiveProcess({ stdinIsTTY: true, env: { YUKIOSHI_NONINTERACTIVE: "0" } })).toBe(true)
  })
})
