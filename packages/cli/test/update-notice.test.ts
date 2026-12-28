import { NodeServices } from "@effect/platform-node"
import { EffectFlock } from "@yukioshi/util/effect-flock"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import { Effect, FileSystem, Layer } from "effect"
import fs from "node:fs"
import path from "node:path"
import { tmpdir } from "./fixture/tmpdir"

// A source checkout never checks for updates, so these tests run as release 0.4.2.
mock.module("../src/version", () => ({
  YUKIOSHI_VERSION: "0.4.2",
  YUKIOSHI_CHANNEL: "latest",
  YUKIOSHI_LOCAL: false,
  YUKIOSHI_ARTIFACT: "yukioshi",
  YUKIOSHI_HIGHLIGHTS: [],
}))
const { Updater } = await import("../src/services/updater")
const Notice = await import("../src/services/update-notice")

const unix = process.platform !== "win32"
const saved = { CI: process.env.CI, disabled: process.env.YUKIOSHI_DISABLE_AUTOUPDATE }

describe.skipIf(!unix)("daily update check and notice", () => {
  let release = "0.5.0"
  let reachable = true
  let requests: string[] = []
  const server = Bun.serve({
    port: 0,
    fetch(request) {
      requests.push(new URL(request.url).pathname)
      if (!reachable || !request.url.endsWith("/releases.atom")) return new Response("", { status: 500 })
      return new Response(`<link href="https://example.test/releases/tag/v${release}"/>`)
    },
  })

  beforeEach(() => {
    release = "0.5.0"
    reachable = true
    requests = []
    delete process.env.CI
    delete process.env.YUKIOSHI_DISABLE_AUTOUPDATE
    process.env.YUKIOSHI_TEST_RELEASE_BASE_URL = `http://localhost:${server.port}`
  })
  afterEach(() => {
    delete process.env.YUKIOSHI_TEST_RELEASE_BASE_URL
    if (saved.CI !== undefined) process.env.CI = saved.CI
    if (saved.disabled !== undefined) process.env.YUKIOSHI_DISABLE_AUTOUPDATE = saved.disabled
  })

  async function setup(update: string) {
    const tmp = await tmpdir()
    const home = await fs.promises.realpath(tmp.path)
    const executable = path.join(home, ".yukioshi/bin/yukioshi")
    fs.mkdirSync(path.dirname(executable), { recursive: true })
    fs.writeFileSync(executable, `#!/bin/sh\necho "$@" > ${home}/started\n`, { mode: 0o755 })
    fs.mkdirSync(path.join(home, "config"))
    fs.writeFileSync(path.join(home, "config/yukioshi.json"), JSON.stringify({ update }))
    const dirs = Object.fromEntries(
      ["data", "cache", "config", "state", "tmp", "bin", "log", "repos"].map((name) => [name, path.join(home, name)]),
    )
    const global = Global.make({ home, ...dirs })
    const use = <A>(body: (service: import("../src/services/updater").Updater.Interface) => Effect.Effect<A, unknown>) =>
      Effect.runPromise(
        Effect.gen(function* () {
          const files = yield* FileSystem.FileSystem
          return yield* Updater.Service.pipe(
            Effect.flatMap(body),
            Effect.provide(Updater.layer),
            Effect.provide(
              LayerNode.compile(EffectFlock.node, {
                replacements: [Global.node.replace(Layer.succeed(Global.Service, global))],
              }),
            ),
            Effect.provideService(Global.Service, global),
            Effect.provideService(FileSystem.FileSystem, {
              ...files,
              realPath: (input) => files.realPath(input === process.execPath ? executable : input),
            }),
          )
        }).pipe(Effect.provide(NodeServices.layer)),
      )
    return { home, state: global.state, use, [Symbol.asyncDispose]: () => tmp[Symbol.asyncDispose]() }
  }

  test("checks once a day and shows what it found once", async () => {
    await using env = await setup("notify")
    expect(await env.use((updater) => updater.run())).toEqual({ type: "available", version: "0.5.0" })
    expect(await env.use((updater) => updater.run())).toBeUndefined()
    expect(requests).toHaveLength(1)
    expect((await env.use((updater) => updater.notice()))?.message).toBe(
      "YukiOshi v0.5.0 is available (you have v0.4.2). Update with: yukioshi upgrade",
    )
    expect(await env.use((updater) => updater.notice())).toBeUndefined()
  })

  test("a failed check is silent and is tried again after an hour", async () => {
    await using env = await setup("notify")
    reachable = false
    expect(await env.use((updater) => updater.run())).toBeUndefined()
    expect(await env.use((updater) => updater.notice())).toBeUndefined()
    const checkedAt = Notice.readState(env.state).checkedAt!
    const wait = checkedAt + Notice.CHECK_INTERVAL_MS - Date.now()
    expect(wait).toBeGreaterThan(Notice.RETRY_AFTER_FAILED_CHECK_MS - 60_000)
    expect(wait).toBeLessThanOrEqual(Notice.RETRY_AFTER_FAILED_CHECK_MS)
  })

  test("a failed install is reported at the next start", async () => {
    await using env = await setup("auto")
    expect(await env.use((updater) => updater.run())).toBeUndefined()
    expect((await env.use((updater) => updater.notice()))?.message).toStartWith(
      "The automatic update to YukiOshi v0.5.0 failed (",
    )
  })

  test("turning updates off also turns off the check and the notice", async () => {
    await using env = await setup("disable")
    Notice.writeState(env.state, { outcome: { kind: "installed", version: "0.4.2", from: "0.4.1", at: 1 } })
    await env.use((updater) => Effect.andThen(updater.run(), updater.background()))
    expect(await env.use((updater) => updater.notice())).toBeUndefined()
    expect(requests).toEqual([])
    expect(fs.existsSync(path.join(env.home, "started"))).toBe(false)
  })

  test("the background check runs the installed program with upgrade --background", async () => {
    await using env = await setup("auto")
    await env.use((updater) => updater.background())
    const started = path.join(env.home, "started")
    for (let i = 0; i < 100 && !fs.existsSync(started); i++) await Bun.sleep(50)
    await Bun.sleep(50)
    expect(fs.readFileSync(started, "utf8").trim()).toBe("upgrade --background")
  })

  test("says which version is running after an install", () => {
    const outcome = { kind: "installed", version: "0.5.0", from: "0.4.2", at: 1 } as const
    expect(Notice.noticeText(outcome, "0.5.0")).toBe("YukiOshi was updated to v0.5.0 automatically.")
    expect(Notice.noticeText(outcome, "0.4.2")).toContain("will be used the next time you start yukioshi")
  })
})
