import { NodeServices } from "@effect/platform-node"
import { EffectFlock } from "@yukioshi/util/effect-flock"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import { AppProcess } from "@yukioshi/util/process"
import { expect, spyOn, test } from "bun:test"
import { Effect, FileSystem, Layer, PlatformError, Stream } from "effect"
import { ChildProcessSpawner } from "effect/process"
import { existsSync, readdirSync, writeFileSync } from "node:fs"
import path from "node:path"
import { Updater } from "../src/services/updater"
import { testEffect } from "../../core/test/lib/effect"

const it = testEffect(NodeServices.layer)

declare const YUKIOSHI_CLI_NAME: string | undefined

function fixture(
  respond: (command: {
    readonly command: string
    readonly args: ReadonlyArray<string>
  }) => Partial<AppProcess.RunResult> & {
    error?: AppProcess.AppProcessError
  } = () => ({}),
  name = "@yukioshi/cli",
  failCleanup = false,
  releasePackage = name,
  formula?: string,
  executableOverride?: (
    root: string,
    home: string,
  ) => Effect.Effect<string, PlatformError.PlatformError, FileSystem.FileSystem>,
) {
  return Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const root = yield* fs.makeTempDirectoryScoped({ prefix: "opencode-updater-" })
    const execPath = process.execPath
    // npm's global layout on POSIX.
    const modules = path.join(root, "lib", "node_modules")
    const executable = executableOverride
      ? yield* executableOverride(root, path.join(root, "home"))
      : formula
        ? path.join(root, "Cellar", formula, "2.0.20", "bin", "yukioshi")
        : path.join(modules, ...name.split("/"), "bin", "yukioshi")
    yield* fs.makeDirectory(path.dirname(executable), { recursive: true })
    yield* fs.writeFileString(executable, "binary")
    if (!formula && !executableOverride)
      yield* fs.writeFileString(
        path.join(modules, ...name.split("/"), "package.json"),
        JSON.stringify({ name, bin: { opencode: "bin/yukioshi" } }),
      )
    const requests: string[] = []
    // The updater uses global fetch; scope this replacement to each install test.
    yield* Effect.acquireRelease(
      Effect.sync(() =>
        spyOn(globalThis, "fetch").mockImplementation(
          Object.assign(
            async (input: string | URL | Request) => {
              const url = input instanceof Request ? input.url : input.toString()
              requests.push(url)
              if (new URL(url).hostname === "formulae.brew.sh") return Response.json({ versions: { stable: "2.0.21" } })
              return Response.json({ version: "2.3.4", metadata: { package: releasePackage } })
            },
            { preconnect: fetch.preconnect },
          ),
        ),
      ),
      (request) => Effect.sync(() => request.mockRestore()),
    )
    const global = Global.make({
      home: path.join(root, "home"),
      data: path.join(root, "data"),
      cache: path.join(root, "cache"),
      config: path.join(root, "config"),
      state: path.join(root, "state"),
      tmp: path.join(root, "tmp"),
      bin: path.join(root, "bin"),
      log: path.join(root, "log"),
      repos: path.join(root, "repos"),
    })
    const commands: string[][] = []
    const paths: Array<string | undefined> = []
    const manifest = path.join(modules, ...name.split("/"), "package.json")
    const updater = yield* Updater.Service.pipe(
      Effect.provide(Updater.layer),
      Effect.provide(
        LayerNode.compile(EffectFlock.node, {
          replacements: [Global.node.replace(Layer.succeed(Global.Service, global))],
        }),
      ),
      Effect.provideService(Global.Service, global),
      Effect.provideService(FileSystem.FileSystem, {
        ...fs,
        remove: (target, options) =>
          failCleanup && target.startsWith(global.cache)
            ? Effect.fail(
                PlatformError.systemError({
                  _tag: "PermissionDenied",
                  module: "FileSystem",
                  method: "remove",
                  pathOrDescriptor: target,
                }),
              )
            : fs.remove(target, options),
        realPath: (input) => (input === execPath ? fs.realPath(executable) : fs.realPath(input)),
      }),
      Effect.provideService(
        AppProcess.Service,
        AppProcess.Service.of({
          ...spawner,
          run: (command) =>
            Effect.suspend(() => {
              if (command._tag !== "StandardCommand") return Effect.die("Unexpected piped install command")
              const args = command.args.map(String)
              commands.push([command.command, ...args])
              paths.push(command.options.env?.PATH?.toString())
              const result = respond({ command: command.command, args })
              if (result.error) return Effect.fail(result.error)
              // Successful installs replace the running copy, which the updater verifies afterwards.
              const installed = args.find((arg) => arg.startsWith(`${name}@`))?.slice(name.length + 1)
              if (!formula && !executableOverride && installed && (result.exitCode ?? 0) === 0)
                writeFileSync(manifest, JSON.stringify({ name, version: installed, bin: { opencode: "bin/yukioshi" } }))
              return Effect.succeed({
                command: command.command,
                exitCode: 0,
                stdout: Buffer.alloc(0),
                stderr: Buffer.alloc(0),
                stdoutTruncated: false,
                stderrTruncated: false,
                ...result,
              })
            }),
          runStream: () => Stream.die("Unexpected streaming install command"),
        }),
      ),
    )
    const prefix = yield* fs.realPath(root)
    // Windows keeps the npm on PATH and its default prefix.
    const prefixArgs = process.platform === "win32" ? [] : ["--prefix", prefix]
    return { updater, commands, paths, requests, global, fs, executable, prefix, prefixArgs }
  })
}

const windows = process.platform === "win32" ? it.live : it.live.skip
const unix = process.platform === "win32" ? it.live.skip : it.live

// Installs a 2.2.7 package at <root>/<directory>, optionally with an npm in <root>/bin.
const installed = (directory: string[], npm = false) =>
  fixture(
    () => ({}),
    "@yukioshi/cli",
    false,
    "@yukioshi/cli",
    undefined,
    (root) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        const pkg = path.join(root, ...directory)
        yield* fs.makeDirectory(pkg, { recursive: true })
        yield* fs.writeFileString(
          path.join(pkg, "package.json"),
          JSON.stringify({ name: "@yukioshi/cli", version: "2.2.7", bin: { yukioshi: "bin/yukioshi" } }),
        )
        if (npm) {
          yield* fs.makeDirectory(path.join(root, "bin"), { recursive: true })
          yield* fs.writeFileString(path.join(root, "bin", "npm"), "npm")
        }
        return path.join(pkg, "bin", "yukioshi")
      }),
  )
const npmGlobal = ["lib", "node_modules", "@yukioshi", "cli"]

// Version managers such as fnm give each Node install its own prefix, while the npm on PATH may belong to another one.
unix("npm only derives a prefix when the running package is that prefix's global package", () =>
  Effect.gen(function* () {
    const test = yield* installed(["lib", "node_modules", "wrapper", "node_modules", "@yukioshi", "cli"], true)
    yield* test.updater.method()
    expect(test.commands[0]).toEqual(["npm", "list", "-g", "--depth=0", "@yukioshi/cli"])
    expect(test.paths[0]).toBeUndefined()
  }),
)

const managers = [
  {
    name: "Volta",
    label: "~/.volta",
    directory: [".volta", "tools", "image", "packages", "@yukioshi", "cli", ...npmGlobal],
    command: "volta install @yukioshi/cli",
  },
  {
    name: "Volta",
    label: "custom VOLTA_HOME",
    directory: ["volta-home", "tools", "image", "packages", "@yukioshi", "cli", ...npmGlobal],
    command: "volta install @yukioshi/cli",
  },
  {
    name: "mise",
    label: "mise npm backend",
    directory: ["mise", "installs", "npm-opencode-cli", "2.2.7", ...npmGlobal],
    command: "mise use -g npm:@yukioshi/cli",
  },
] as const

managers.forEach((manager) => {
  it.live(`${manager.label} installs print the ${manager.name} command instead of updating in place`, () =>
    Effect.gen(function* () {
      const test = yield* installed([...manager.directory], true)
      expect(yield* test.updater.method()).toBeUndefined()
      const latest = yield* test.updater.managed()
      const pinned = yield* test.updater.managed("v2.2.6")
      expect(latest?.title).toBe(`YukiOshi is managed by ${manager.name}`)
      expect(latest?.command).toBe(`${manager.command}@2.3.4`)
      expect(pinned?.command).toBe(`${manager.command}@2.2.6`)
      const applied = yield* test.updater.apply("2.3.4").pipe(Effect.flip)
      expect(applied.message).toBe(`YukiOshi is managed by ${manager.name}. Update it with ${manager.command}@2.3.4`)
    }),
  )
})
;[
  ["mise", "installs", "node", "24.22.2"],
  [".volta", "tools", "image", "node", "22.23.4"],
].forEach((node) => {
  it.live(`npm globals under ${node.slice(0, 3).join("/")} stay npm installs`, () =>
    Effect.gen(function* () {
      const test = yield* installed([...node, ...npmGlobal])
      expect(yield* test.updater.managed()).toBeUndefined()
      yield* test.updater.method()
      expect(test.commands).toHaveLength(5)
    }),
  )
})

it.live("vp removes the package from its managed global store", () =>
  Effect.gen(function* () {
    const test = yield* fixture()
    const removal = test.updater.removal("vp")
    if (!removal) return yield* Effect.die("Expected vp removal command")
    expect(removal.command).toEqual(["vp", "uninstall", "-g", "@yukioshi/cli"])
    yield* removal.run
    expect(test.commands).toEqual([["vp", "uninstall", "-g", "@yukioshi/cli"]])
  }),
)
it.live("upgrade refuses every method before it looks up or runs anything", () =>
  Effect.gen(function* () {
    const test = yield* fixture()
    yield* Effect.forEach(Updater.methods, (method) =>
      test.updater.upgrade(method, "v2.3.4-beta.1").pipe(
        Effect.flip,
        Effect.map((error) => expect(error).toMatchObject({ title: "YukiOshi cannot upgrade itself yet" })),
      ),
    )
    expect(test.commands).toEqual([])
    expect(test.requests).toEqual([])
  }),
)

it.live("invalid version targets never execute a command or create a cache", () =>
  Effect.gen(function* () {
    const test = yield* fixture()
    yield* Effect.forEach(Updater.methods, (method) =>
      Effect.forEach(
        ["", "latest", "2.3", "01.2.3", "vv2.3.4", "2.3.4; echo unsafe", "--global", "v2.3.4\n--force"],
        (version) =>
          Effect.gen(function* () {
            const error = yield* test.updater.upgrade(method, version).pipe(Effect.flip)
            expect(error.message).toBe(`Invalid version: ${version}`)
          }),
      ),
    )
    expect(test.commands).toEqual([])
    expect(yield* test.fs.exists(test.global.cache)).toBe(false)
  }),
)

;(["npm", "pnpm", "bun", "yarn", "vp", undefined] as const).forEach((method) => {
  it.live(`method detection identifies ${method ?? "an unknown installation"} using the V2 package`, () =>
    Effect.gen(function* () {
      const test = yield* fixture((command) => ({
        stdout: Buffer.from(
          command.command === method
            ? method === "vp"
              ? JSON.stringify([{ name: "@yukioshi/cli", version: "2.3.4" }])
              : "@yukioshi/cli@2.3.4"
            : command.command === "vp"
              ? "[]"
              : "yukioshi-ai@1.0.0",
        ),
      }))
      expect(yield* test.updater.method()).toBe(method)
      expect(test.commands).toEqual([
        ["npm", "list", "-g", "--depth=0", ...test.prefixArgs, "@yukioshi/cli"],
        ["pnpm", "list", "-g", "--depth=0", "@yukioshi/cli"],
        ["bun", "pm", "ls", "-g"],
        ["yarn", "global", "list"],
        ["vp", "list", "-g", "--json", "@yukioshi/cli"],
      ])
    }),
  )
})

it.live("method detection tolerates unavailable package managers", () =>
  Effect.gen(function* () {
    const test = yield* fixture((command) =>
      command.command === "yarn"
        ? { stdout: Buffer.from("@yukioshi/cli@2.3.4") }
        : { error: new AppProcess.AppProcessError({ command: command.command }) },
    )
    expect(yield* test.updater.method()).toBe("yarn")
    expect(test.commands).toHaveLength(5)
  }),
)

it.live("vp detection ignores no-match output that repeats the package name", () =>
  Effect.gen(function* () {
    const test = yield* fixture((command) => ({
      stdout: Buffer.from(command.command === "vp" ? "No global packages matching '@yukioshi/cli'." : ""),
    }))
    expect(yield* test.updater.method()).toBeUndefined()
  }),
)

it.live("Homebrew Core installs check the Core formula", () =>
  Effect.gen(function* () {
    const test = yield* fixture(() => ({}), "@yukioshi/cli", false, "anomalyco/tap/opencode-v2", "opencode")
    expect(yield* test.updater.method()).toBe("brew")
    expect(yield* test.updater.latest()).toBe("2.0.21")
    // An explicitly selected method keeps its own release source.
    expect(yield* test.updater.latest("npm")).toBe("2.3.4")
    expect(test.requests).toEqual([
      "https://formulae.brew.sh/api/formula/opencode.json",
      "https://opencode.ai/update/api/local/cli/npm?current=local",
    ])
  }),
)
;["opencode-v2", "opencode-beta"].forEach((formula) => {
  it.live(`Homebrew tap installs of ${formula} use the published tap formula`, () =>
    Effect.gen(function* () {
      const test = yield* fixture(() => ({}), "@yukioshi/cli", false, `anomalyco/tap/${formula}`, formula)
      expect(yield* test.updater.method()).toBe("brew")
      expect(yield* test.updater.latest()).toBe("2.3.4")
      expect(test.requests).toEqual(["https://opencode.ai/update/api/local/cli/homebrew?current=local"])
    }),
  )
})

const winget = (search: Partial<AppProcess.RunResult>) =>
  fixture(
    (command) => (command.args[0] === "search" ? search : {}),
    "@yukioshi/cli",
    false,
    "@yukioshi/cli",
    undefined,
    (root) =>
      Effect.succeed(
        path.join(
          root,
          "AppData",
          "Local",
          "Microsoft",
          "WinGet",
          "Packages",
          "Anomaly.OpenCode_Microsoft.Winget.Source_8wekyb3d8bbwe",
          "yukioshi.exe",
        ),
      ),
  )
const wingetArgs = [
  "--id",
  "Anomaly.YukiOshi",
  "--exact",
  "--source",
  "winget",
  "--accept-source-agreements",
  "--disable-interactivity",
]

it.live("WinGet installs check and remove the version in the WinGet index", () =>
  Effect.gen(function* () {
    const test = yield* winget({
      stdout: Buffer.from(
        "Name     Id               Version\r\n------------------------------\r\nOpenCode Anomaly.YukiOshi 2.0.28\r\n",
      ),
    })
    expect(yield* test.updater.method()).toBe("winget")
    expect(yield* test.updater.latest()).toBe("2.0.28")
    const removal = test.updater.removal("winget")
    if (!removal) return yield* Effect.die("Expected winget removal command")
    yield* removal.run
    expect(test.commands).toEqual([
      ["winget", "search", ...wingetArgs],
      ["winget", "uninstall", ...wingetArgs],
    ])
    // WinGet moderates submissions, so the YukiOshi release service may list a version WinGet cannot install yet.
    expect(test.requests).toEqual([])
  }),
)

it.live("WinGet update checks report a missing package instead of a version", () =>
  Effect.gen(function* () {
    const test = yield* winget({
      exitCode: -1978335212,
      stdout: Buffer.from("No package found matching input criteria.\r\n"),
    })
    const error = yield* test.updater.latest().pipe(Effect.flip)
    expect(error.message).toBe("No package found matching input criteria.")
  }),
)

// Links are named opencode-upgrade-<pid>-<random>.exe; read them from inside the installer run.
const links = (directory: string) =>
  existsSync(directory) ? readdirSync(directory).filter((name) => name.startsWith("opencode-")) : []
const upgradeLinks = (directory: string) =>
  links(directory).filter((name) => name.startsWith(`opencode-upgrade-${process.pid}-`))

windows("windows keeps the uninstall link in the temporary directory, not the removed cache", () =>
  Effect.gen(function* () {
    const layout = { tmp: "" }
    const test = yield* fixture(() => {
      expect(upgradeLinks(layout.tmp)).toHaveLength(1)
      return {}
    })
    layout.tmp = test.global.tmp
    yield* test.fs.makeDirectory(test.global.cache, { recursive: true })
    const removal = test.updater.removal("bun")
    if (!removal) return yield* Effect.die("Expected bun removal command")
    yield* removal.run
    expect(test.commands).toEqual([["bun", "remove", "--global", "@yukioshi/cli"]])
    expect(links(test.global.cache)).toEqual([])
    expect(links(test.global.tmp)).toEqual([])
  }),
)

unix("curl method detection resolves symlinked home directories", () =>
  Effect.gen(function* () {
    const test = yield* fixture(
      () => ({}),
      "@yukioshi/cli",
      false,
      "@yukioshi/cli",
      undefined,
      (root, home) =>
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem
          const realHome = path.join(root, "real-home")
          const bin = path.join(realHome, ".opencode", "bin", "yukioshi")
          yield* fs.makeDirectory(path.dirname(bin), { recursive: true })
          yield* fs.symlink(realHome, home)
          return bin
        }),
    )
    expect(yield* test.updater.method()).toBe("curl")
    expect(test.commands).toEqual([])
  }),
)

test("Node distribution honors the compile-time CLI name", async () => {
  const child = Bun.spawn(
    [
      process.execPath,
      "test",
      import.meta.path,
      "--define",
      'YUKIOSHI_CLI_NAME="opencode2-node"',
      "--test-name-pattern",
      "^Node distribution detects the npm package under its compile-time name$",
    ],
    {
      cwd: path.join(import.meta.dir, ".."),
      stdout: "ignore",
      stderr: "pipe",
      // Bun 1.4 can reuse cached modules compiled with different --define values.
      env: { ...process.env, BUN_RUNTIME_TRANSPILER_CACHE_PATH: "0" },
    },
  )
  const [code, stderr] = await Promise.all([child.exited, new Response(child.stderr).text()])
  expect(code, stderr).toBe(0)
  expect(stderr).toContain("1 pass")
})

if (typeof YUKIOSHI_CLI_NAME === "string" && YUKIOSHI_CLI_NAME === "opencode2-node") {
  it.live("Node distribution detects the npm package under its compile-time name", () =>
    Effect.gen(function* () {
      const test = yield* fixture(
        (command) => ({
          stdout: Buffer.from(command.command === "npm" ? "@yukioshi/cli-node@2.3.4" : ""),
        }),
        "@yukioshi/cli-node",
      )
      expect(yield* test.updater.method()).toBe("npm")
      expect(test.commands).toEqual([
        ["npm", "list", "-g", "--depth=0", ...test.prefixArgs, "@yukioshi/cli-node"],
        ["pnpm", "list", "-g", "--depth=0", "@yukioshi/cli-node"],
        ["bun", "pm", "ls", "-g"],
        ["yarn", "global", "list"],
        ["vp", "list", "-g", "--json", "@yukioshi/cli-node"],
      ])
    }),
  )
}
