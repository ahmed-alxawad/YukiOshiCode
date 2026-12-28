// Starts the real program from source against a stand-in model server, in a throwaway home.
// Same interface as the fork's test/lib/cli-process.ts, so that its end-to-end tests move over as they are.
import { test, type TestOptions } from "bun:test"
import { Duration, Effect, type Scope } from "effect"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { it } from "../../../core/test/lib/effect"
import { transpilerCache } from "../fixture/environment"
import { TestLLMServer } from "./llm-server"
import { serviceHomes } from "./service-home"
import { userShell } from "./user-shell"
import { testProviderConfig } from "./test-provider"
import { requestToolResults } from "../e2e/helpers"

const cliEntry = path.resolve(import.meta.dir, "../../src/index.ts")

// The preload that packages/cli/bunfig.toml names; the program starts in another folder, where Bun does not see it.
// As an option in the environment it also reaches the server that the program starts.
const preload = Bun.resolveSync("@opentui/solid/preload", path.resolve(import.meta.dir, "../.."))

export const testModelID = "test/test-model"

// Nothing is inherited from the test process except what is needed to run programs.
function isolatedEnv(home: string, configJson: string): Record<string, string> {
  return {
    PATH: process.env.PATH ?? "",
    // Where a test run from source finds the Windows sandbox helper; an installed program ships it beside itself.
    ...(process.env.YUKIOSHI_SANDBOX_WINDOWS_PATH
      ? { YUKIOSHI_SANDBOX_WINDOWS_PATH: process.env.YUKIOSHI_SANDBOX_WINDOWS_PATH }
      : {}),
    // Every Windows program can rely on these; without PATHEXT, PowerShell does not wait for a program it starts.
    ...(process.platform === "win32"
      ? { PATHEXT: process.env.PATHEXT ?? ".COM;.EXE;.BAT;.CMD", SystemRoot: process.env.SystemRoot ?? "C:\\Windows" }
      : {}),
    TMPDIR: os.tmpdir(),
    BUN_RUNTIME_TRANSPILER_CACHE_PATH: transpilerCache,
    BUN_OPTIONS: `--preload=${preload}`,
    YUKIOSHI_TEST_HOME: home,
    HOME: home,
    PWD: home,
    XDG_CONFIG_HOME: path.join(home, ".config"),
    XDG_DATA_HOME: path.join(home, ".local", "share"),
    XDG_STATE_HOME: path.join(home, ".local", "state"),
    XDG_CACHE_HOME: path.join(home, ".cache"),
    YUKIOSHI_CONFIG_CONTENT: configJson,
    YUKIOSHI_DISABLE_PROJECT_CONFIG: "1",
    YUKIOSHI_DISABLE_AUTOUPDATE: "1",
    YUKIOSHI_DISABLE_AUTOCOMPACT: "1",
    YUKIOSHI_DISABLE_MODELS_FETCH: "1",
    YUKIOSHI_DISABLE_FREE_MODELS: "1",
    YUKIOSHI_DISABLE_FILEWATCHER: "1",
    YUKIOSHI_DISABLE_KEYCHAIN: "1",
    YUKIOSHI_DISABLE_SHARE: "1",
    YUKIOSHI_AUTH_CONTENT: "{}",
    // Only this computer may be reached: anything else goes to a port where nothing listens.
    HTTP_PROXY: "http://127.0.0.1:9",
    HTTPS_PROXY: "http://127.0.0.1:9",
    NO_PROXY: "127.0.0.1,localhost",
  }
}

export type RunResult = {
  readonly exitCode: number
  readonly stdout: string
  readonly stderr: string
  readonly durationMs: number
}

export type RunHandle = {
  /** Ends the process at once, with no chance to clean up. */
  readonly kill: () => void
  readonly interrupt: () => void
  readonly result: Effect.Effect<RunResult>
}

export type SpawnOpts = {
  readonly timeoutMs?: number
  readonly env?: Record<string, string>
  readonly cwd?: string
}

export type RunOpts = SpawnOpts & {
  readonly model?: string
  readonly agent?: string
  readonly format?: "default" | "json"
  readonly command?: string
  readonly printLogs?: boolean
  readonly permission?: Record<string, "ask" | "allow" | "deny">
  readonly extraArgs?: string[]
}

export type ServeOpts = SpawnOpts & {
  readonly port?: number
  readonly hostname?: string
  readonly extraArgs?: string[]
  readonly readyTimeoutMs?: number
}

export type ServeHandle = {
  readonly stderr: () => string
  readonly url: string
  readonly hostname: string
  readonly port: number
  readonly kill: () => void
  readonly exited: Promise<number>
}

export type YukiOshiCli = {
  readonly run: (message: string, opts?: RunOpts) => Effect.Effect<RunResult>
  readonly startRun: (message: string, opts?: RunOpts) => Effect.Effect<RunHandle, never, Scope.Scope>
  readonly serve: (opts?: ServeOpts) => Effect.Effect<ServeHandle, Error, Scope.Scope>
  readonly spawn: (args: string[], opts?: SpawnOpts) => Effect.Effect<RunResult>
  readonly expectExit: (result: RunResult, expected: number, label?: string) => void
  readonly parseJsonEvents: (stdout: string) => Array<Record<string, unknown>>
}

export type CliFixture = {
  readonly llm: TestLLMServer["Service"]
  readonly home: string
  readonly yukioshi: YukiOshiCli
}

export function withCliFixture<A, E>(
  fn: (input: CliFixture) => Effect.Effect<A, E, Scope.Scope>,
): Effect.Effect<A, E | unknown, Scope.Scope> {
  return Effect.gen(function* () {
    const llm = yield* TestLLMServer
    // Tests also write next to the home ("<home>-config" and the like), so all of it lives in one folder.
    const root = yield* Effect.acquireRelease(
      // The native form also spells out the short names of Windows (RUNNER~1), as the program does.
      Effect.sync(() => fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "yc-e2e-")))),
      (dir) => Effect.sync(() => fs.rmSync(dir, { recursive: true, force: true, maxRetries: 20 })),
    )
    const home = path.join(root, "home")
    fs.mkdirSync(home)
    const env = isolatedEnv(home, JSON.stringify(testProviderConfig(llm.url)))
    // Every settings and state folder a command of this test ran with: its background service is stopped at the end.
    const services = serviceHomes()

    const start = (args: string[], opts?: SpawnOpts) => {
      const childEnv = { ...env, PWD: opts?.cwd ?? home, ...opts?.env }
      services.prepare(childEnv)
      userShell(childEnv)
      return Bun.spawn([process.execPath, cliEntry, ...args], {
        cwd: opts?.cwd ?? home,
        env: childEnv,
        // A piped stdin would be read as part of the prompt.
        stdin: "ignore",
        stdout: "pipe",
        stderr: "pipe",
      })
    }

    const launch = Effect.fnUntraced(function* (args: string[], opts?: SpawnOpts) {
      const started = Date.now()
      const proc = yield* Effect.acquireRelease(
        Effect.sync(() => start(args, opts)),
        (child) =>
          Effect.promise(async () => {
            child.kill(9)
            await child.exited
          }),
      )
      const stdout = new Response(proc.stdout).text()
      const stderr = new Response(proc.stderr).text()
      const timer = setTimeout(() => proc.kill(9), opts?.timeoutMs ?? 150_000)
      return {
        interrupt: () => proc.kill("SIGINT"),
        kill: () => proc.kill(9),
        result: Effect.promise(async () => {
          const exitCode = await proc.exited
          clearTimeout(timer)
          return {
            exitCode,
            stdout: normalizeLines(await stdout),
            stderr: normalizeLines(await stderr),
            durationMs: Date.now() - started,
          }
        }),
      } satisfies RunHandle
    })

    const spawn = (args: string[], opts?: SpawnOpts) =>
      launch(args, opts).pipe(
        Effect.flatMap((handle) => handle.result),
        Effect.scoped,
      )

    const runArgs = (message: string, opts?: RunOpts) => {
      const argv = ["run"]
      if (opts?.printLogs) argv.push("--print-logs")
      argv.push("--model", opts?.model ?? testModelID)
      if (opts?.agent) argv.push("--agent", opts.agent)
      if (opts?.format) argv.push("--format", opts.format)
      if (opts?.command) argv.push("--command", opts.command)
      if (opts?.extraArgs) argv.push(...opts.extraArgs)
      argv.push(message)
      return argv
    }

    const runOpts = (opts?: RunOpts): SpawnOpts | undefined => {
      if (!opts?.permission) return opts
      const config = { ...testProviderConfig(llm.url), permission: opts.permission }
      return { ...opts, env: { ...opts.env, YUKIOSHI_CONFIG_CONTENT: JSON.stringify(config) } }
    }

    const serve = Effect.fnUntraced(function* (opts?: ServeOpts) {
      const argv = ["serve", "--port", String(opts?.port ?? 0)]
      if (opts?.hostname) argv.push("--hostname", opts.hostname)
      if (opts?.extraArgs) argv.push(...opts.extraArgs)
      const proc = yield* Effect.acquireRelease(
        Effect.sync(() => start(argv, opts)),
        (child) =>
          Effect.promise(async () => {
            child.kill()
            const force = setTimeout(() => child.kill(9), 5_000)
            await child.exited
            clearTimeout(force)
          }),
      )
      const stderr: string[] = []
      void drain(proc.stderr, (text) => stderr.push(text))
      const url = yield* Effect.callback<string, Error>((resume) => {
        const timeout = opts?.readyTimeoutMs ?? 90_000
        const timer = setTimeout(
          () => resume(Effect.fail(new Error(`serve not ready within ${timeout}ms\n${stderr.join("").slice(-2000)}`))),
          timeout,
        )
        let output = ""
        void drain(proc.stdout, (text) => {
          output += text
          const match = output.match(/listening on (http:\/\/\S+?)\/?\s/)
          if (!match) return
          clearTimeout(timer)
          resume(Effect.succeed(match[1]!))
        })
      })
      const parsed = new URL(url)
      return {
        url,
        hostname: parsed.hostname,
        port: Number(parsed.port),
        stderr: () => stderr.join(""),
        kill: () => proc.kill(),
        exited: proc.exited,
      } satisfies ServeHandle
    })

    const yukioshi: YukiOshiCli = {
      run: (message, opts) => spawn(runArgs(message, opts), runOpts(opts)),
      startRun: (message, opts) => launch(runArgs(message, opts), runOpts(opts)),
      serve,
      spawn,
      expectExit,
      parseJsonEvents,
    }

    // A command without --standalone starts the background service of its home, which keeps running after it. The
    // service holds files in the folder (Windows then cannot delete it) and its port.
    return yield* fn({ llm, home, yukioshi }).pipe(
      // A failed expectation about a file says nothing of why: what the tools answered does.
      Effect.tapCause(() => printToolResults(llm)),
      Effect.ensuring(stopBackgroundServices(yukioshi, home, services)),
    )
  }).pipe(Effect.provide(TestLLMServer.layer))
}

function printToolResults(llm: TestLLMServer["Service"]) {
  return llm.inputs.pipe(
    Effect.map((inputs) => {
      const results = requestToolResults(inputs.at(-1) ?? {})
      if (results.length > 0) console.error(`tool results of the failed test:\n${results.join("\n").slice(-3000)}`)
    }),
  )
}

// Stops the service of every home the test used, also after a failure or a timeout, then makes sure none is left. A
// home where no service ever started is not an error: the stop answers 0.
function stopBackgroundServices(yukioshi: YukiOshiCli, home: string, services: ReturnType<typeof serviceHomes>) {
  return Effect.gen(function* () {
    const failed: string[] = []
    for (const service of services.list()) {
      const result = yield* yukioshi.spawn(["service", "stop"], { cwd: home, env: service.env, timeoutMs: 30_000 })
      if (result.exitCode !== 0) failed.push(`service stop exited ${result.exitCode}: ${result.stderr.slice(-1000)}`)
    }
    failed.push(...(yield* Effect.promise(() => services.leftovers())))
    if (failed.length > 0) return yield* Effect.die(new Error(failed.join("\n")))
  })
}

// Bun abandons a test that runs out of time, and its finalizers never run. The body is therefore ended a little
// earlier, so that the services and folders of the test are still cleaned up.
function deadline(options?: number | TestOptions) {
  const timeout = typeof options === "number" ? options : options?.timeout
  return <A, E, R>(body: Effect.Effect<A, E, R>) =>
    timeout === undefined
      ? body
      : body.pipe(Effect.timeout(Duration.millis(timeout - Math.min(60_000, timeout / 4))))
}

async function drain(stream: ReadableStream<Uint8Array>, chunk: (text: string) => void) {
  const decoder = new TextDecoder()
  for await (const bytes of stream) chunk(decoder.decode(bytes, { stream: true }))
}

function parseJsonEvents(stdout: string): Array<Record<string, unknown>> {
  return stdout
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .map((line) => JSON.parse(line) as Record<string, unknown>)
}

function normalizeLines(value: string) {
  return value.replaceAll("\r\n", "\n")
}

function expectExit(result: RunResult, expected: number, label = "yukioshi") {
  if (result.exitCode === expected) return
  console.error(`[${label}] stderr:\n${result.stderr.slice(-2000)}\nstdout:\n${result.stdout.slice(-500)}`)
  throw new Error(`${label}: expected exit ${expected}, got ${result.exitCode} after ${result.durationMs}ms`)
}

type Body<A, E> = (input: CliFixture) => Effect.Effect<A, E, Scope.Scope>

// Subprocess tests run against the real clock.
export const cliIt = {
  live: <A, E>(name: string, body: Body<A, E>, opts?: number | TestOptions) =>
    it.live(name, () => withCliFixture((input) => body(input).pipe(deadline(opts))), opts),
  /** The product lacks what this test demands. R/port/e2e.md says what, and who has to add it. */
  failing: <A, E>(name: string, body: Body<A, E>, opts?: number | TestOptions) =>
    test.failing(
      name,
      () => Effect.runPromise(Effect.scoped(withCliFixture((input) => body(input).pipe(deadline(opts))))),
      opts,
    ),
}
