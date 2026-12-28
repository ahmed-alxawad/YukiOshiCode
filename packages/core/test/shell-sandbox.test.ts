import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdirSync, rmSync } from "node:fs"
import path from "path"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import * as ShellSandbox from "@yukioshi/core/shell-sandbox"

const project = { directory: "/work/app/pkg", worktree: "/work/app" }

describe("shell sandbox settings", () => {
  test("a project file can turn the sandbox on but not off", () => {
    const global = { enabled: false }
    expect(ShellSandbox.tighten(global, [{ enabled: true }])).toEqual({ enabled: true })
    expect(ShellSandbox.tighten(global, [{ enabled: false }])).toEqual({ enabled: false })
  })

  test("a project file can close the network but not open it", () => {
    expect(ShellSandbox.tighten({ network: "allow" }, [{ network: "deny" }])).toEqual({ network: "deny" })
    expect(ShellSandbox.tighten({ network: "deny" }, [{ network: "allow" }])).toEqual({ network: "deny" })
  })

  test("a project file cannot add writable folders", () => {
    expect(ShellSandbox.tighten(undefined, [{ writablePaths: ["/etc"] }])).toBeUndefined()
  })

  test("the global file keeps its own folders", () => {
    expect(ShellSandbox.tighten({ writablePaths: ["~/scratch"] }, [{ enabled: true }])).toEqual({
      writablePaths: ["~/scratch"],
      enabled: true,
    })
  })
})

describe("shell sandbox documents", () => {
  const global = "/home/user/.config/yukioshi"

  test("the global file is the user's own and a project file only tightens", () => {
    const settings = ShellSandbox.fromDocuments(
      [
        { path: `${global}/yukioshi.json`, sandbox: { enabled: false, writablePaths: ["~/scratch"] } },
        { path: "/work/app/yukioshi.json", sandbox: { enabled: true, network: "deny", writablePaths: ["/etc"] } },
      ],
      global,
    )
    expect(settings).toEqual({ enabled: true, network: "deny", writablePaths: ["~/scratch"] })
  })

  test("a project file cannot turn the sandbox off", () => {
    const settings = ShellSandbox.fromDocuments(
      [
        { path: `${global}/yukioshi.json` },
        { path: "/work/app/yukioshi.json", sandbox: { enabled: false } },
      ],
      global,
    )
    expect(settings).toBeUndefined()
  })

  test("config given in the environment counts as a project file", () => {
    const settings = ShellSandbox.fromDocuments([{ sandbox: { network: "allow", enabled: false } }], global)
    expect(settings).toBeUndefined()
  })
})

describe("shell sandbox state", () => {
  let previous: string | undefined

  beforeEach(() => {
    previous = process.env["YUKIOSHI_SANDBOX_DEFAULT"]
    process.env["YUKIOSHI_SANDBOX_DEFAULT"] = "off"
  })

  afterEach(() => {
    if (previous === undefined) delete process.env["YUKIOSHI_SANDBOX_DEFAULT"]
    else process.env["YUKIOSHI_SANDBOX_DEFAULT"] = previous
  })

  test("enabled false is off", async () => {
    const result = await Effect.runPromise(ShellSandbox.state(project, { enabled: false }))
    expect(result.kind).toBe("off")
  })

  test("enabled true is on and required", async () => {
    const result = await Effect.runPromise(ShellSandbox.state(project, { enabled: true }))
    expect(result.kind).toBe("on")
    if (result.kind === "on") expect(result.required).toBe(true)
  })

  test("the default is off when the environment turns it off", async () => {
    const result = await Effect.runPromise(ShellSandbox.state(project, undefined))
    expect(result.kind).toBe("off")
  })

  test("a remote shell backend is never confined by default", async () => {
    delete process.env["YUKIOSHI_SANDBOX_DEFAULT"]
    const result = await Effect.runPromise(ShellSandbox.state(project, undefined, true))
    expect(result.kind).toBe("off")
  })
})

describe("shell sandbox profile", () => {
  test("relative writable folders resolve against the project root", () => {
    const profile = ShellSandbox.profile(project, { writablePaths: ["build"] })
    expect(profile.filesystem.allowWrite.map((rule) => rule.path)).toContain(path.resolve("/work/app", "build"))
  })

  test("a home-relative writable folder expands to the home folder", () => {
    const profile = ShellSandbox.profile(project, { writablePaths: ["~/scratch"] })
    expect(profile.filesystem.allowWrite.map((rule) => rule.path)).toContain(
      path.join(Global.Path.home, "scratch"),
    )
  })

  test("the network setting is passed to the profile", () => {
    expect(ShellSandbox.profile(project, { network: "deny" }).network.mode).toBe("deny")
    expect(ShellSandbox.profile(project, undefined).network.mode).toBe("allow")
  })

  test("a settings folder in the home folder is hidden from reads when it exists", () => {
    const folder = path.join(Global.Path.home, ".yukioshi")
    mkdirSync(folder, { recursive: true })
    try {
      // The Windows sandbox limits writing only (the user is told so), so reads are hidden on the other systems.
      expect(ShellSandbox.profile(project, undefined, "linux").filesystem.denyRead).toContain(folder)
      expect(ShellSandbox.profile(project, undefined, "win32").filesystem.denyRead).toEqual([])
    } finally {
      rmSync(folder, { recursive: true, force: true })
    }
  })

  test("YukiOshi's own config folder is write-protected", () => {
    const profile = ShellSandbox.profile(project, undefined)
    expect(profile.filesystem.denyWrite.map((rule) => rule.path)).toContain(Global.Path.config)
  })
})
