import { Global } from "@yukioshi/util/global"
import { EffectFlock } from "@yukioshi/util/effect-flock"
import { fetchWithTimeout } from "@yukioshi/util/fetch-timeout"
import { YUKIOSHI_CHANNEL, YUKIOSHI_LOCAL, YUKIOSHI_VERSION } from "../version"
import { Context, Duration, Effect, FileSystem, Layer, Ref } from "effect"
import { parse, type ParseError } from "jsonc-parser"
import path from "node:path"
import { spawn } from "node:child_process"
import {
  canReplace,
  detectAsset,
  GITHUB_REPOSITORY,
  installRelease,
  markVerified,
  releaseBaseUrl,
  testReleaseBaseUrl,
} from "./release"
import { action, parseReleaseVersion, type Policy } from "./updater-action"
import { errorMessage } from "../util/error"
import {
  CHECK_INTERVAL_MS,
  isDue,
  noticeText,
  readState,
  RETRY_AFTER_FAILED_CHECK_MS,
  takeNotice,
  upgradeCommand,
  writeState,
  type Outcome,
} from "./update-notice"
import { childEnvironment } from "@yukioshi/util/child-env"

// Each download of the release may take this long. YUKIOSHI_UPGRADE_TIMEOUT_MS sets it, as in 0.4.2 (five minutes).
const upgradeTimeoutMs = () => {
  const value = Number(process.env.YUKIOSHI_UPGRADE_TIMEOUT_MS)
  return Number.isFinite(value) && value > 0 ? value : 5 * 60_000
}

// The install scripts are the only published way to install YukiOshi: there is no package-manager release.
export const methods = ["curl"] as const

export type Method = (typeof methods)[number]
export type RunResult = { readonly type: "available" | "installed"; readonly version: string }
export type CheckResult = RunResult | { readonly type: "unavailable"; readonly message: string }

export class UpgradeError extends Error {
  readonly title: string
  readonly detail: string
  readonly command?: string
  readonly retry: string

  constructor(
    input: {
      readonly title: string
      readonly detail: string
      readonly command?: string
      readonly retry: string
    },
    options?: ErrorOptions,
  ) {
    super(input.detail, options)
    this.name = "UpgradeError"
    this.title = input.title
    this.detail = input.detail
    this.command = input.command
    this.retry = input.retry
  }
}

export type Notice = { readonly outcome: Outcome; readonly message: string }

export interface Interface {
  /** What an earlier check did and the user has not seen yet. Reading it marks it seen. */
  readonly notice: () => Effect.Effect<Notice | undefined>
  /** Starts today's check in a process of its own, for commands that may end before it does. */
  readonly background: () => Effect.Effect<void>
  readonly run: (onInstall?: (version: string) => void) => Effect.Effect<RunResult | undefined>
  readonly check: () => Effect.Effect<CheckResult | undefined, Error>
  readonly apply: (version: string) => Effect.Effect<void, Error>
  readonly method: () => Effect.Effect<Method | undefined>
  readonly latest: () => Effect.Effect<string, Error>
  readonly upgrade: (method: Method, version: string) => Effect.Effect<void, Error>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/cli/Updater") {}

export function decodePolicy(text: string): Policy | undefined {
  // The CLI only projects this host-level preference instead of initializing
  // the location-scoped server configuration graph.
  const errors: ParseError[] = []
  const input: unknown = parse(text, errors, { allowTrailingComma: true })
  if (errors.length || typeof input !== "object" || input === null) return
  if ("update" in input) {
    const value = input.update
    if (value === "disable" || value === "notify" || value === "auto") return value
    return
  }
  if (!("autoupdate" in input)) return
  if (input.autoupdate === false) return "disable"
  if (input.autoupdate === "notify") return "notify"
  if (input.autoupdate === true) return "auto"
}

const unknownInstall =
  "Could not detect how YukiOshi was installed. Run the install script again, or pass --method curl to replace this binary."

const make = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const global = yield* Global.Service
  const flock = yield* EffectFlock.Service
  const installedVersion = yield* Ref.make(YUKIOSHI_VERSION)
  const executable = yield* fs.realPath(process.execPath).pipe(Effect.orElseSucceed(() => process.execPath))
  const binary = process.platform === "win32" ? "yukioshi.exe" : "yukioshi"
  // Where the install scripts put the program.
  const installed = yield* Effect.forEach([".yukioshi", ".local"], (directory) => {
    const file = path.resolve(global.home, directory, "bin", binary)
    return fs.realPath(file).pipe(Effect.orElseSucceed(() => file))
  })
  // This process runs, so a binary that the last update installed has proven that it starts.
  yield* Effect.sync(() => markVerified(global.cache, executable, YUKIOSHI_VERSION)).pipe(Effect.ignoreCause)

  const readPolicy = Effect.fnUntraced(function* () {
    const names = ["config.json", "opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"]
    const values = yield* Effect.forEach(names, (name) =>
      fs.readFileString(path.join(global.config, name)).pipe(
        Effect.map(decodePolicy),
        Effect.orElseSucceed(() => undefined),
      ),
    )
    return values.findLast((value) => value !== undefined) ?? "auto"
  })

  const method = () => Effect.sync((): Method | undefined => (installed.includes(executable) ? "curl" : undefined))

  const lookupError = (cause: unknown) =>
    new UpgradeError(
      {
        title: "Could not check for YukiOshi updates",
        detail: errorMessage(cause),
        retry: "Check your network, then run yukioshi upgrade again, or name a version.",
      },
      { cause },
    )

  const get = async (url: string, signal: AbortSignal) => {
    const response = await fetchWithTimeout(url, { signal })
    if (!response.ok) throw new Error(`${url} returned HTTP ${response.status}`)
    return response
  }

  // The release feed comes first: unlike api.github.com it is not limited to 60 requests an hour per address.
  const latest = () =>
    Effect.tryPromise({
      try: async (signal) => {
        const feed = await get(`${releaseBaseUrl()}/releases.atom`, signal)
          .then((response) => response.text())
          .catch(() => "")
        const fromFeed = feed.match(/\/releases\/tag\/v([^"'<\s]+)/)?.[1]
        if (fromFeed) return fromFeed
        if (testReleaseBaseUrl()) throw new Error("no release in the test feed")
        const response = await get(`https://api.github.com/repos/${GITHUB_REPOSITORY}/releases/latest`, signal)
        const data = (await response.json()) as { tag_name?: unknown }
        if (typeof data.tag_name !== "string") throw new Error("GitHub returned no release tag")
        return data.tag_name.replace(/^v/, "")
      },
      catch: lookupError,
    })

  const upgrade = Effect.fnUntraced(function* (_method: Method, input: string) {
    if (!parseReleaseVersion(input)) return yield* Effect.fail(new Error(`Invalid version: ${input}`))
    const version = input.trim().replace(/^v/, "")
    const failure = (detail: string, cause?: unknown) =>
      new UpgradeError(
        {
          title: "Could not upgrade YukiOshi",
          detail,
          retry: "Fix the issue above, then run yukioshi upgrade again.",
        },
        cause === undefined ? undefined : { cause },
      )
    // A source checkout runs inside Bun, which must never be replaced.
    if (path.basename(executable).toLowerCase() !== binary)
      return yield* Effect.fail(failure(`${executable} is not an installed YukiOshi binary.`))
    const asset = detectAsset()
    if (!asset) return yield* Effect.fail(failure(`There is no release for ${process.platform}-${process.arch}.`))
    yield* Effect.scoped(
      Effect.gen(function* () {
        // Other YukiOshi processes may be installing at the same time.
        yield* flock.acquire("cli-upgrade", undefined, { timeoutMs: Duration.toMillis("15 minutes") })
        yield* Effect.tryPromise(() =>
          installRelease({
            version,
            asset,
            execPath: executable,
            workDir: global.cache,
            timeoutMs: upgradeTimeoutMs(),
            warn: (message) => process.emitWarning(message),
          }),
        )
      }),
    ).pipe(
      Effect.mapError((error) => {
        const cause = "cause" in error && error.cause instanceof Error ? error.cause : error
        return failure(errorMessage(cause), cause)
      }),
    )
  })

  // The setting that turns updates off also turns off the check and its notice.
  const settings = Effect.fnUntraced(function* () {
    const env = process.env
    const skip = YUKIOSHI_LOCAL
      ? "local-install"
      : env.YUKIOSHI_DISABLE_AUTOUPDATE && !["0", "false"].includes(env.YUKIOSHI_DISABLE_AUTOUPDATE.toLowerCase())
        ? "disabled-by-env"
        : env.CI && !["0", "false"].includes(env.CI.toLowerCase())
          ? "ci"
          : undefined
    return { skip, policy: skip ? ("disable" as const) : yield* readPolicy() }
  })

  const inspect = Effect.fnUntraced(function* () {
    // Development aid: offer the latest release even where no check would run.
    if (process.env.YUKIOSHI_ALWAYS_NOTIFY_UPDATE) return { policy: "notify" as const, version: yield* latest() }
    const { skip, policy } = yield* settings()
    if (policy === "disable") {
      yield* Effect.logInfo("update check skipped", {
        reason: skip ?? "policy-disabled",
        version: YUKIOSHI_VERSION,
        channel: YUKIOSHI_CHANNEL,
      })
      return undefined
    }
    const state = readState(global.state)
    if (!isDue(state)) return undefined
    const current = yield* Ref.get(installedVersion)
    // A failed lookup (rate limit, 5xx, offline) must not silence checks for a day: retry in an hour.
    const version = yield* latest().pipe(
      Effect.tapError(() =>
        Effect.sync(() =>
          writeState(global.state, {
            ...state,
            checkedAt: Date.now() - CHECK_INTERVAL_MS + RETRY_AFTER_FAILED_CHECK_MS,
          }),
        ),
      ),
    )
    const next = action(current, version, policy)
    yield* Effect.logInfo("update check", { current, latest: version, action: next })
    if (next === "none") {
      writeState(global.state, { checkedAt: Date.now(), latest: version })
      return undefined
    }
    // Without a place to install to, or the right to write there, the user is only told.
    const found = (yield* method()) !== undefined
    const replaceable = found && canReplace(executable)
    return {
      policy: replaceable ? next : ("notify" as const),
      version,
      from: current,
      reason:
        parseReleaseVersion(version)?.major !== parseReleaseVersion(current)?.major
          ? ("major" as const)
          : parseReleaseVersion(version)?.prerelease.length
            ? ("prerelease" as const)
            : policy === "notify"
              ? ("notify" as const)
              : found
                ? ("not-writable" as const)
                : ("unknown-method" as const),
      command: upgradeCommand(found, version),
    }
  })

  const notice = Effect.fn("cli.updater.notice")(function* () {
    if ((yield* settings()).policy === "disable") return undefined
    const outcome = takeNotice(global.state)
    return outcome && { outcome, message: noticeText(outcome, YUKIOSHI_VERSION) }
  })

  const background = Effect.fn("cli.updater.background")(function* () {
    if ((yield* settings()).policy === "disable" || !isDue(readState(global.state))) return
    // A source checkout runs inside Bun, which must never be started as YukiOshi.
    if (path.basename(executable).toLowerCase() !== binary) return
    yield* Effect.sync(() => {
      const child = spawn(executable, ["upgrade", "--background"], {
        env: childEnvironment(),
        detached: true,
        stdio: "ignore",
        windowsHide: true,
      })
      child.on("error", () => {})
      child.unref()
    }).pipe(Effect.ignoreCause)
  })

  const install = Effect.fnUntraced(function* (version: string) {
    const detected = yield* method()
    if (!detected) return yield* Effect.fail(new Error(unknownInstall))
    yield* upgrade(detected, version)
    yield* Ref.set(installedVersion, version)
    yield* Effect.logInfo("updated YukiOshi", { to: version })
  })

  const apply = Effect.fn("cli.updater.apply")(install)

  const check = Effect.fn("cli.updater.check")(function* () {
    if (YUKIOSHI_LOCAL)
      return {
        type: "unavailable" as const,
        message: "This build runs from a source checkout. Use an installed YukiOshi release to check for updates.",
      }
    if (!(yield* method())) return { type: "unavailable" as const, message: unknownInstall }
    const version = yield* latest()
    const current = yield* Ref.get(installedVersion)
    if (action(current, version, "auto") !== "none") return { type: "available" as const, version }
    // An earlier check may have installed the update while this client is still running.
    return current === YUKIOSHI_VERSION ? undefined : { type: "installed" as const, version: current }
  })

  const run = Effect.fn("cli.updater.run")(
    function* (onInstall: (version: string) => void = () => {}) {
      const result = yield* inspect()
      if (!result) return undefined
      const record = (outcome: Outcome) => {
        // The development aid reports no `from`, and leaves no notice behind.
        if (result.from !== undefined)
          writeState(global.state, { checkedAt: Date.now(), latest: result.version, outcome })
      }
      const base = { version: result.version, from: result.from ?? YUKIOSHI_VERSION, at: Date.now() }
      if (result.policy === "notify") {
        record({ kind: "available", ...base, reason: result.reason ?? "notify", command: result.command ?? "" })
        return { type: "available" as const, version: result.version }
      }
      onInstall(result.version)
      yield* install(result.version).pipe(
        Effect.tapError((error) =>
          Effect.sync(() => record({ kind: "failed", ...base, reason: errorMessage(error) })),
        ),
      )
      record({ kind: "installed", ...base })
      return { type: "installed" as const, version: result.version }
    },
    Effect.catch((error) => Effect.logWarning("update check failed", { error }).pipe(Effect.as(undefined))),
  )

  return Service.of({ run, check, apply, method, latest, upgrade, notice, background })
})

export const layer = Layer.effect(Service, make)

export * as Updater from "./updater"
export { action, type Action, type Policy } from "./updater-action"
