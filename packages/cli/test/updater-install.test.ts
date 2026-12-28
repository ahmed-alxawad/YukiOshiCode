import { NodeServices } from "@effect/platform-node"
import { EffectFlock } from "@yukioshi/util/effect-flock"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { describe, expect, spyOn, test } from "bun:test"
import { spawnSync } from "child_process"
import { createHash, generateKeyPairSync, sign } from "crypto"
import { Effect, FileSystem, Layer } from "effect"
import fs from "fs"
import os from "os"
import path from "path"
import * as Release from "../src/services/release"
import { Updater } from "../src/services/updater"

type Release = {
  version: string
  script?: string
  sums?: "wrong" | "missing" | "huge" | "unlisted"
  sig?: "valid" | "raw" | "tampered" | "other-key"
  files?: string[]
}

async function tmpdir() {
  const dir = await fs.promises.mkdtemp(path.join(os.tmpdir(), "yukioshi-updater-"))
  return { path: dir, [Symbol.asyncDispose]: () => fs.promises.rm(dir, { recursive: true, force: true }) }
}

const testKey = generateKeyPairSync("ed25519")
const otherKey = generateKeyPairSync("ed25519")
const spki = (k: typeof testKey) => k.publicKey.export({ type: "spki", format: "der" }).toString("base64")

function archive(dir: string, script: string, files: string[] = []) {
  const stage = fs.mkdtempSync(path.join(dir, "stage-"))
  fs.writeFileSync(path.join(stage, "yukioshi"), script, { mode: 0o755 })
  for (const name of files) fs.writeFileSync(path.join(stage, name), name)
  const out = path.join(stage, "release.tar.gz")
  const tar = spawnSync("tar", ["-czf", out, "-C", stage, "yukioshi", ...files])
  if (tar.status !== 0) throw new Error(String(tar.stderr))
  return fs.readFileSync(out)
}

function fakeRelease(dir: string, asset: string, release: Release) {
  const requests: string[] = []
  // The headers each request arrived with, so a test can see what the updater sent.
  const seen: Headers[] = []
  const body = archive(dir, release.script ?? `#!/bin/sh\necho ${release.version}\n`, release.files)
  const hash = createHash("sha256").update(body).digest("hex")
  const server = Bun.serve({
    port: 0,
    fetch(req) {
      const url = new URL(req.url)
      requests.push(url.pathname)
      seen.push(req.headers)
      if (url.pathname === "/releases.atom")
        return new Response(
          `<feed><entry><link href="https://github.com/x/y/releases/tag/v${release.version}"/></entry></feed>`,
        )
      const prefix = `/releases/download/v${release.version}/`
      if (url.pathname === prefix + asset) return new Response(body)
      if (url.pathname === prefix + "SHA256SUMS.sig") {
        if (!release.sig) return new Response("not found", { status: 404 })
        const signed = Buffer.from(`${hash}  ${asset}\n`)
        const data = release.sig === "tampered" ? Buffer.from(`${hash}  ${asset}\n# x\n`) : signed
        const raw = sign(null, data, (release.sig === "other-key" ? otherKey : testKey).privateKey)
        return new Response(release.sig === "raw" ? raw : raw.toString("base64"))
      }
      if (url.pathname === prefix + "SHA256SUMS") {
        if (release.sums === "missing") return new Response("not found", { status: 404 })
        if (release.sums === "huge") return new Response(new Uint8Array(2 * 1024 * 1024).fill(97))
        if (release.sums === "unlisted") return new Response(`${hash}  yukioshi-other.tar.gz\n`)
        return new Response(`${release.sums === "wrong" ? "0".repeat(64) : hash}  ${asset}\n`)
      }
      return new Response("not found", { status: 404 })
    },
  })
  return { server, requests, seen, url: server.url.toString().replace(/\/$/, "") }
}

const unix = process.platform !== "win32"

describe.skipIf(!unix)("installRelease", () => {
  const asset = "yukioshi-linux-x64.tar.gz"

  async function setup(
    release: Release,
    signing?: { key?: string; requiredFrom?: string },
    warn?: (m: string) => void,
    folder = "",
  ) {
    const tmp = await tmpdir()
    const binDir = path.join(tmp.path, folder, "bin")
    fs.mkdirSync(binDir, { recursive: true })
    const execPath = path.join(binDir, "yukioshi")
    fs.writeFileSync(execPath, "#!/bin/sh\necho 0.4.1\n", { mode: 0o755 })
    const fake = fakeRelease(tmp.path, asset, release)
    const install = () =>
      Release.installRelease({
        version: release.version,
        asset,
        execPath,
        workDir: path.join(tmp.path, "work"),
        baseUrl: fake.url,
        signing,
        warn,
      })
    return {
      tmp,
      binDir,
      execPath,
      install,
      version: () => spawnSync(execPath, ["--version"], { encoding: "utf8" }).stdout.trim(),
      [Symbol.asyncDispose]: async () => {
        void fake.server.stop(true)
        await tmp[Symbol.asyncDispose]()
      },
    }
  }

  test("installs a verified release and keeps the old binary as a backup", async () => {
    await using env = await setup({ version: "0.5.0" })
    await env.install()
    expect(env.version()).toBe("0.5.0")
    expect(fs.readFileSync(env.execPath + ".old", "utf8")).toContain("echo 0.4.1")
    expect(fs.readdirSync(env.binDir).sort()).toEqual(["yukioshi", "yukioshi.old"])
  })

  test("keeps the licence files beside the bin folder of the install script, and nowhere else", async () => {
    const release = { version: "0.5.0", files: ["LICENSE", "THIRD-PARTY-NOTICES.md"] }
    await using own = await setup(release, undefined, undefined, ".yukioshi")
    await own.install()
    expect(fs.readdirSync(path.dirname(own.binDir)).sort()).toEqual(["LICENSE", "THIRD-PARTY-NOTICES.md", "bin"])

    await using shared = await setup(release, undefined, undefined, ".local")
    await shared.install()
    expect(fs.readdirSync(path.dirname(shared.binDir))).toEqual(["bin"])
  })

  test("refuses an archive that does not match SHA256SUMS", async () => {
    await using env = await setup({ version: "0.5.0", sums: "wrong" })
    await expect(env.install()).rejects.toThrow("does not match its SHA256SUMS checksum")
    expect(env.version()).toBe("0.4.1")
    expect(fs.readdirSync(env.binDir)).toEqual(["yukioshi"])
  })

  describe("SHA256SUMS signature", () => {
    const key = spki(testKey)
    test("accepts a valid signature (base64 and raw)", async () => {
      for (const sig of ["valid", "raw"] as const) {
        await using env = await setup({ version: "0.5.0", sig }, { key })
        await env.install()
        expect(env.version()).toBe("0.5.0")
      }
    })
    test("rejects a tampered SHA256SUMS", async () => {
      await using env = await setup({ version: "0.5.0", sig: "tampered" }, { key })
      await expect(env.install()).rejects.toThrow("signature of SHA256SUMS is not valid")
      expect(env.version()).toBe("0.4.1")
    })
    test("rejects a signature from another key", async () => {
      await using env = await setup({ version: "0.5.0", sig: "other-key" }, { key })
      await expect(env.install()).rejects.toThrow("signature of SHA256SUMS is not valid")
      expect(env.version()).toBe("0.4.1")
    })
    test("missing .sig is allowed with a warning below the cutoff, or with no cutoff", async () => {
      for (const requiredFrom of ["0.6.0", undefined]) {
        const warnings: string[] = []
        await using env = await setup({ version: "0.5.0" }, { key, requiredFrom }, (m) => warnings.push(m))
        await env.install()
        expect(env.version()).toBe("0.5.0")
        expect(warnings.length).toBe(1)
      }
    })
    test("missing .sig is refused from the cutoff on", async () => {
      await using env = await setup({ version: "0.5.0" }, { key, requiredFrom: "0.5.0" })
      await expect(env.install()).rejects.toThrow("must be signed")
      expect(env.version()).toBe("0.4.1")
    })
    test("no key configured leaves behaviour unchanged, even with a bad .sig", async () => {
      await using env = await setup({ version: "0.5.0", sig: "tampered" }, { key: "" })
      await env.install()
      expect(env.version()).toBe("0.5.0")
    })
  })

  test("refuses a release without SHA256SUMS", async () => {
    await using env = await setup({ version: "0.5.0", sums: "missing" })
    await expect(env.install()).rejects.toThrow("no SHA256SUMS")
    expect(env.version()).toBe("0.4.1")
  })

  test("refuses a SHA256SUMS larger than 1 MiB", async () => {
    await using env = await setup({ version: "0.5.0", sums: "huge" })
    await expect(env.install()).rejects.toThrow("SHA256SUMS is larger")
    expect(env.version()).toBe("0.4.1")
  })
  test("refuses an archive that SHA256SUMS does not list", async () => {
    await using env = await setup({ version: "0.5.0", sums: "unlisted" })
    await expect(env.install()).rejects.toThrow("is not listed")
    expect(env.version()).toBe("0.4.1")
  })

  test("keeps the current binary when the new one does not start", async () => {
    await using env = await setup({ version: "0.5.0", script: "#!/bin/sh\nexit 3\n" })
    await expect(env.install()).rejects.toThrow("failed its start check")
    expect(env.version()).toBe("0.4.1")
    expect(fs.readdirSync(env.binDir)).toEqual(["yukioshi"])
  })
})

describe.skipIf(!unix)("update safety", () => {
  const asset = "yukioshi-linux-x64.tar.gz"
  const good = (v: string) => `#!/bin/sh\necho ${v}\n`

  async function setup() {
    const tmp = await tmpdir()
    const binDir = path.join(tmp.path, "bin")
    fs.mkdirSync(binDir)
    const execPath = path.join(binDir, "yukioshi")
    fs.writeFileSync(execPath, good("0.4.1"), { mode: 0o755 })
    const servers: { stop: (force: boolean) => unknown }[] = []
    const install = async (version: string, script?: string) => {
      const fake = fakeRelease(tmp.path, asset, { version, script })
      servers.push(fake.server)
      await Release.installRelease({
        version,
        asset,
        execPath,
        workDir: path.join(tmp.path, "work"),
        baseUrl: fake.url,
      })
    }
    return {
      tmp,
      binDir,
      execPath,
      install,
      [Symbol.asyncDispose]: async () => {
        for (const server of servers) void server.stop(true)
        await tmp[Symbol.asyncDispose]()
      },
    }
  }

  test("rejects a binary that prints its version but fails a real command", async () => {
    await using env = await setup()
    const script = `#!/bin/sh\nif [ "$1" = "--version" ]; then echo 0.5.0; else echo boom >&2; exit 99; fi\n`
    await expect(env.install("0.5.0", script)).rejects.toThrow("failed a real command")
    expect(fs.readFileSync(env.execPath, "utf8")).toContain("echo 0.4.1")
  })

  test("the test release URL is ignored outside tests unless the unsafe flag is set", () => {
    const url = "http://127.0.0.1:9"
    const write = process.stderr.write.bind(process.stderr)
    const logged: string[] = []
    process.stderr.write = ((chunk: string) => (logged.push(String(chunk)), true)) as typeof process.stderr.write
    try {
      expect(
        Release.testReleaseBaseUrl({ YUKIOSHI_TEST_RELEASE_BASE_URL: url, NODE_ENV: "production" }),
      ).toBeUndefined()
      expect(Release.testReleaseBaseUrl({ YUKIOSHI_TEST_RELEASE_BASE_URL: url, NODE_ENV: "test" })).toBe(url)
      expect(
        Release.testReleaseBaseUrl({ YUKIOSHI_TEST_RELEASE_BASE_URL: url, YUKIOSHI_UNSAFE_DEV_RELEASE_URL: "1" }),
      ).toBe(url)
    } finally {
      process.stderr.write = write
    }
    expect(logged.join("")).toContain("ignoring YUKIOSHI_TEST_RELEASE_BASE_URL")
  })
})

describe.skipIf(!unix)("binary swap", () => {
  async function setup() {
    const tmp = await tmpdir()
    const execPath = path.join(tmp.path, "yukioshi")
    const staged = path.join(tmp.path, ".yukioshi.new")
    fs.writeFileSync(execPath, "#!/bin/sh\necho old\n", { mode: 0o755 })
    fs.writeFileSync(staged, "#!/bin/sh\necho new\n", { mode: 0o755 })
    const run = () => spawnSync(execPath, [], { encoding: "utf8" }).stdout.trim()
    return { tmp, execPath, staged, run, [Symbol.asyncDispose]: () => tmp[Symbol.asyncDispose]() }
  }
  const boom = () => Promise.reject(new Error("killed"))

  test("on Linux/macOS never moves the current binary away; the swap is one rename over it", async () => {
    await using env = await setup()
    const renames: string[] = []
    await Release.swapBinary({
      execPath: env.execPath,
      staged: env.staged,
      windows: false,
      ops: { rename: async (a, b) => (renames.push(a), fs.renameSync(a, b)) },
    })
    expect(renames).toEqual([env.staged])
    expect(env.run()).toBe("new")
    expect(fs.readFileSync(env.execPath + ".old", "utf8")).toContain("echo old")
  })

  test("a failure at any step leaves a working binary", async () => {
    for (const step of ["rm", "link", "copyFile", "rename"] as const) {
      await using env = await setup()
      await Release.swapBinary({
        execPath: env.execPath,
        staged: env.staged,
        windows: false,
        ops: { [step]: boom, ...(step === "link" ? { copyFile: boom } : {}) },
      }).catch(() => {})
      expect(["old", "new"]).toContain(env.run())
    }
  })

  test("Windows order restores the old binary when the new one cannot be put in place", async () => {
    await using env = await setup()
    let calls = 0
    await expect(
      Release.swapBinary({
        execPath: env.execPath,
        staged: env.staged,
        windows: true,
        ops: { rename: async (a, b) => (++calls === 2 ? boom() : fs.renameSync(a, b)) },
      }),
    ).rejects.toThrow("could not put the new binary in place")
    expect(env.run()).toBe("old")
  })

  test("Windows: a restore that fails once is retried, so the old binary comes back", async () => {
    await using env = await setup()
    let calls = 0
    await expect(
      Release.swapBinary({
        execPath: env.execPath,
        staged: env.staged,
        windows: true,
        ops: { rename: async (a, b) => (++calls === 2 || calls === 3 ? boom() : fs.renameSync(a, b)) },
      }),
    ).rejects.toThrow("could not put the new binary in place")
    expect(env.run()).toBe("old")
  })

  test("Windows: tells how to go back when even the restore fails", async () => {
    await using env = await setup()
    let calls = 0
    await expect(
      Release.swapBinary({
        execPath: env.execPath,
        staged: env.staged,
        windows: true,
        ops: { rename: async (a, b) => (++calls === 1 ? fs.renameSync(a, b) : boom()) },
      }),
    ).rejects.toThrow(`to go back, rename ${env.execPath}.old to ${env.execPath}`)
  })

  test("Windows: a still-running .old that cannot be removed is skipped, not an error", async () => {
    await using env = await setup()
    fs.writeFileSync(env.execPath + ".old", "running")
    const busy = Object.assign(new Error("EBUSY: resource busy or locked"), { code: "EBUSY" })
    await Release.swapBinary({
      execPath: env.execPath,
      staged: env.staged,
      windows: true,
      ops: { rm: () => Promise.reject(busy) },
    })
    expect(env.run()).toBe("new")
    expect(fs.readFileSync(env.execPath + ".old", "utf8")).toBe("running")
    expect(fs.readFileSync(`${env.execPath}.old.${process.pid}`, "utf8")).toContain("echo old")
    const eperm = Object.assign(new Error("EPERM"), { code: "EPERM" })
    await Release.cleanStaleBackups(env.execPath, { rm: () => Promise.reject(eperm) })
    await Release.cleanStaleBackups(env.execPath)
    expect(fs.existsSync(`${env.execPath}.old.${process.pid}`)).toBe(false)
  })

  test("an update download larger than the limit is aborted while streaming", async () => {
    await using env = await setup()
    let sent = 0
    const server = Bun.serve({
      port: 0,
      fetch(req) {
        const url = new URL(req.url)
        if (url.pathname.endsWith("SHA256SUMS")) return new Response(`${"a".repeat(64)}  yukioshi-linux-x64.tar.gz\n`)
        if (url.pathname.endsWith(".sig")) return new Response("not found", { status: 404 })
        const chunk = new Uint8Array(64 * 1024)
        return new Response(
          new ReadableStream({
            async pull(controller) {
              await Bun.sleep(1)
              sent += chunk.length
              controller.enqueue(chunk)
            },
          }),
        )
      },
    })
    try {
      await expect(
        Release.installRelease({
          version: "0.5.0",
          asset: "yukioshi-linux-x64.tar.gz",
          execPath: env.execPath,
          workDir: path.join(env.tmp.path, "work"),
          baseUrl: server.url.toString().replace(/\/$/, ""),
          maxBytes: 1024 * 1024,
        }),
      ).rejects.toThrow("refusing it")
      expect(sent).toBeLessThan(8 * 1024 * 1024)
      expect(Release.downloadLimit()).toBe(1024 ** 3)
      expect(Release.downloadLimit(100 * 1024 * 1024)).toBe(300 * 1024 * 1024)
    } finally {
      void server.stop(true)
    }
  })
})

// The layer as the program builds it, with this process standing in for the binary at `executable`.
function updater<A>(home: string, executable: string, use: (service: Updater.Interface) => Effect.Effect<A, unknown>) {
  const global = Global.make({
    home,
    data: path.join(home, "data"),
    cache: path.join(home, "cache"),
    config: path.join(home, "config"),
    state: path.join(home, "state"),
    tmp: path.join(home, "tmp"),
    bin: path.join(home, "bin"),
    log: path.join(home, "log"),
    repos: path.join(home, "repos"),
  })
  return Effect.runPromise(
    Effect.gen(function* () {
      const files = yield* FileSystem.FileSystem
      return yield* Updater.Service.pipe(
        Effect.flatMap(use),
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
}

describe.skipIf(!unix)("updater", () => {
  async function setup(directory: string) {
    const tmp = await tmpdir()
    const home = await fs.promises.realpath(tmp.path)
    const executable = path.join(home, directory, "yukioshi")
    fs.mkdirSync(path.dirname(executable), { recursive: true })
    fs.writeFileSync(executable, "#!/bin/sh\necho 0.4.2\n", { mode: 0o755 })
    const asset = Release.detectAsset()!
    const fake = fakeRelease(home, asset, { version: "0.5.0" })
    const requests = spyOn(globalThis, "fetch")
    process.env.YUKIOSHI_TEST_RELEASE_BASE_URL = fake.url
    return {
      home,
      executable,
      fake,
      urls: () => requests.mock.calls.map((call) => String(call[0])),
      [Symbol.asyncDispose]: async () => {
        delete process.env.YUKIOSHI_TEST_RELEASE_BASE_URL
        requests.mockRestore()
        void fake.server.stop(true)
        await tmp[Symbol.asyncDispose]()
      },
    }
  }

  test("upgrades an installed binary from this project's release and nothing else", async () => {
    await using env = await setup(".yukioshi/bin")
    const result = await updater(env.home, env.executable, (service) =>
      Effect.gen(function* () {
        const method = yield* service.method()
        const latest = yield* service.latest()
        yield* service.upgrade(method!, latest)
        return { method, latest }
      }),
    )
    expect(result).toEqual({ method: "curl", latest: "0.5.0" })
    expect(spawnSync(env.executable, ["--version"], { encoding: "utf8" }).stdout.trim()).toBe("0.5.0")
    expect(env.urls().length).toBeGreaterThan(0)
    expect(env.urls().filter((url) => !url.startsWith(env.fake.url))).toEqual([])
  })

  // Update requests are anonymous: a sign-in token or cookie in them would leak to the release host.
  test("update requests carry no sign-in data or token headers", async () => {
    await using env = await setup(".yukioshi/bin")
    await updater(env.home, env.executable, (service) =>
      Effect.gen(function* () {
        const method = yield* service.method()
        const latest = yield* service.latest()
        yield* service.upgrade(method!, latest)
      }),
    )
    expect(env.fake.seen.length).toBeGreaterThan(0)
    const secret = /authoriz|cookie|token|api-?key|secret|session|password/i
    const sent = env.fake.seen.flatMap((headers) => [...headers.keys()])
    expect(sent.filter((name) => secret.test(name))).toEqual([])
  })

  test("YUKIOSHI_ALWAYS_NOTIFY_UPDATE offers the latest release without installing it", async () => {
    await using env = await setup(".yukioshi/bin")
    process.env.YUKIOSHI_ALWAYS_NOTIFY_UPDATE = "1"
    try {
      const result = await updater(env.home, env.executable, (service) => service.run())
      expect(result).toEqual({ type: "available", version: "0.5.0" })
      expect(fs.readFileSync(env.executable, "utf8")).toContain("echo 0.4.2")
    } finally {
      delete process.env.YUKIOSHI_ALWAYS_NOTIFY_UPDATE
    }
  })

  test("does not call a binary outside the install directories an installation", async () => {
    await using env = await setup("elsewhere")
    expect(await updater(env.home, env.executable, (service) => service.method())).toBeUndefined()
  })

  test("never replaces a program that is not yukioshi", async () => {
    await using env = await setup(".yukioshi/bin")
    const bun = path.join(env.home, "bun")
    fs.writeFileSync(bun, "bun")
    await expect(updater(env.home, bun, (service) => service.upgrade("curl", "0.5.0"))).rejects.toThrow(
      "not an installed YukiOshi binary",
    )
    expect(fs.readFileSync(bun, "utf8")).toBe("bun")
  })
})
