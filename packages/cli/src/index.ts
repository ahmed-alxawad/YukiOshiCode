#!/usr/bin/env bun

import { ensurePluginRuntime } from "@yukioshi/plugin/runtime"
import { NodeRuntime, NodeServices } from "@effect/platform-node"
import { Cause, Effect } from "effect"
import { defaultTeardown, getErrorReported } from "effect/Runtime"
import { Commands } from "./commands/commands"
import { registerMiniLoader } from "./commands/mini-loader"
import { Runtime } from "./framework/runtime"
import { Observability } from "@yukioshi/util/observability"
import { Updater } from "./services/updater"
import { YUKIOSHI_ARTIFACT, YUKIOSHI_CHANNEL, YUKIOSHI_LOCAL, YUKIOSHI_VERSION } from "./version"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Global } from "@yukioshi/util/global"
import embeddedSandboxHelper from "./agent-backend/bundled-sandbox-helper"
import { AppProcess } from "@yukioshi/util/process"
import { Config } from "./config"
import { Npm } from "@yukioshi/util/npm"
import { EffectFlock } from "@yukioshi/util/effect-flock"
import { redactArgs } from "./util/redact-args"
import { Heap } from "./heap"
import { CpuProfile } from "./cpu-profile"
import { ShutdownDeadline } from "./shutdown-deadline"
import { ChildRegistry } from "@yukioshi/util/child-registry"

// Keep requests to the local service off any proxy. Bun reads lowercase `no_proxy` alone whenever it is set, so both
// spellings get the same merged list.
const noProxy = [
  ...new Set(
    [process.env.NO_PROXY, process.env.no_proxy, "127.0.0.1,localhost,::1"].flatMap((value) =>
      (value ?? "").split(",").flatMap((entry) => entry.trim() || []),
    ),
  ),
].join(",")

process.env.NO_PROXY = noProxy
process.env.no_proxy = noProxy

// The pane's OSC 7577 program resume token must not reach any child: the service, shells or session environments.
delete process.env.OSC7577_TOKEN

ensurePluginRuntime()

if (process.env.YUKIOSHI_SSH_ASKPASS_PORT) {
  const { askpass } = await import("./ssh-askpass")
  process.exit(await Effect.runPromise(askpass.pipe(Effect.provide(NodeServices.layer))))
}

// The command sandbox helper inside this build, for an installation without one beside the program.
// Only Windows has one, and only there does the start wait for this module.
if (process.platform === "win32") {
  const { setEmbeddedHelper } = await import("@yukioshi/core/sandbox-helper")
  setEmbeddedHelper(embeddedSandboxHelper, Global.Path.data)
}

// What a killed session or a power cut left behind by the Windows sandbox.
if (process.platform === "win32")
  void import("@yukioshi/core/shell-sandbox")
    .then((sandbox) => sandbox.releaseLeftovers())
    .catch((error) => console.warn(`yukioshi: could not clean up after the sandbox: ${error}`))

let terminated = false

const loggedArgs = redactArgs(process.argv.slice(2))

registerMiniLoader(() => import("./commands/handlers/mini"))

const Handlers = Runtime.handlers(Commands, {
  $: () => import("./commands/handlers/default"),
  upgrade: () => import("./commands/handlers/upgrade"),
  uninstall: () => import("./commands/handlers/uninstall"),
  trust: () => import("./commands/handlers/trust"),
  acp: () => import("./commands/handlers/acp"),
  api: () => import("./commands/handlers/api"),
  doctor: () => import("./commands/handlers/doctor"),
  status: () => import("./commands/handlers/support/status"),
  logs: () => import("./commands/handlers/support/logs"),
  dump: () => import("./commands/handlers/support/dump"),
  "bug-report": () => import("./commands/handlers/support/bug-report"),
  backup: () => import("./commands/handlers/backup"),
  "import-backup": () => import("./commands/handlers/import-backup"),
  jobs: () => import("./commands/handlers/jobs"),
  attach: () => import("./commands/handlers/attach"),
  auth: {
    list: () => import("./commands/handlers/auth/list"),
    login: () => import("./commands/handlers/auth/login"),
    logout: () => import("./commands/handlers/auth/logout"),
    export: () => import("./commands/handlers/auth/export"),
    import: () => import("./commands/handlers/auth/import"),
    switch: () => import("./commands/handlers/auth/switch"),
  },
  login: () => import("./commands/handlers/auth/login"),
  debug: {
    agents: () => import("./commands/handlers/debug/agents"),
    agentd: () => import("./commands/handlers/debug/agentd"),
    "vm-image": {
      pull: () => import("./commands/handlers/debug/vm-image/pull"),
    },
    "vm-signin": {
      login: () => import("./commands/handlers/debug/vm-signin/login"),
      status: () => import("./commands/handlers/debug/vm-signin/status"),
      remove: () => import("./commands/handlers/debug/vm-signin/remove"),
    },
    skill: () => import("./commands/handlers/debug/skill"),
    agent: () => import("./commands/handlers/debug/agent"),
    config: () => import("./commands/handlers/debug/config"),
    "heap-dump": () => import("./commands/handlers/debug/heap-dump"),
    paths: () => import("./commands/handlers/debug/paths"),
    "repo-map": () => import("./commands/handlers/debug/repo-map"),
    sandbox: () => import("./commands/handlers/debug/sandbox"),
    startup: () => import("./commands/handlers/debug/startup"),
    info: () => import("./commands/handlers/debug/info"),
    scrap: () => import("./commands/handlers/debug/scrap"),
    file: {
      search: () => import("./commands/handlers/debug/file/search"),
      list: () => import("./commands/handlers/debug/file/list"),
      read: () => import("./commands/handlers/debug/file/read"),
    },
  },
  mcp: {
    list: () => import("./commands/handlers/mcp/list"),
    add: () => import("./commands/handlers/mcp/add"),
    auth: () => import("./commands/handlers/mcp/auth"),
    logout: () => import("./commands/handlers/mcp/logout"),
    debug: () => import("./commands/handlers/mcp/debug"),
  },
  plugin: {
    list: () => import("./commands/handlers/plugin/list"),
    add: () => import("./commands/handlers/plugin/add"),
    check: () => import("./commands/handlers/plugin/check"),
    update: () => import("./commands/handlers/plugin/update"),
    remove: () => import("./commands/handlers/plugin/remove"),
  },
  agent: {
    validate: () => import("./commands/handlers/agent/validate"),
    list: () => import("./commands/handlers/agent/list"),
    show: () => import("./commands/handlers/agent/show"),
    create: () => import("./commands/handlers/agent/create"),
  },
  skill: {
    add: () => import("./commands/handlers/skill/add"),
    list: () => import("./commands/handlers/skill/list"),
    remove: () => import("./commands/handlers/skill/remove"),
    update: () => import("./commands/handlers/skill/update"),
    doctor: () => import("./commands/handlers/skill/doctor"),
    journey: () => import("./commands/handlers/skill/journey"),
    pin: () => import("./commands/handlers/skill/pin"),
    unpin: () => import("./commands/handlers/skill/unpin"),
    archive: () => import("./commands/handlers/skill/archive"),
    restore: () => import("./commands/handlers/skill/restore"),
  },
  hooks: {
    list: () => import("./commands/handlers/hooks/list"),
  },
  db: {
    $: () => import("./commands/handlers/db/shell"),
    path: () => import("./commands/handlers/db/path"),
  },
  models: () => import("./commands/handlers/models"),
  completion: () => import("./commands/handlers/completion"),
  changelog: () => import("./commands/handlers/changelog"),
  stats: () => import("./commands/handlers/stats"),
  mini: () => import("./commands/handlers/mini"),
  run: () => import("./commands/handlers/run"),
  batch: () => import("./commands/handlers/batch"),
  machine: {
    add: () => import("./commands/handlers/machine/add"),
    list: () => import("./commands/handlers/machine/list"),
    remove: () => import("./commands/handlers/machine/remove"),
    update: () => import("./commands/handlers/machine/update"),
  },
  pair: () => import("./commands/handlers/pair"),
  reload: () => import("./commands/handlers/reload"),
  checkpoint: {
    list: () => import("./commands/handlers/checkpoint/list"),
    show: () => import("./commands/handlers/checkpoint/show"),
    restore: () => import("./commands/handlers/checkpoint/restore"),
    prune: () => import("./commands/handlers/checkpoint/prune"),
  },
  undo: () => import("./commands/handlers/undo"),
  export: () => import("./commands/handlers/export"),
  import: () => import("./commands/handlers/import"),
  tasks: () => import("./commands/handlers/tasks"),
  indexing: () => import("./commands/handlers/indexing"),
  pr: () => import("./commands/handlers/pr"),
  watch: () => import("./commands/handlers/watch"),
  generate: () => import("./commands/handlers/generate"),
  session: {
    list: () => import("./commands/handlers/session/list"),
    delete: () => import("./commands/handlers/session/delete"),
    export: () => import("./commands/handlers/session/export"),
    import: () => import("./commands/handlers/session/import"),
  },
  schedule: {
    add: () => import("./commands/handlers/schedule/add"),
    list: () => import("./commands/handlers/schedule/list"),
    blueprints: () => import("./commands/handlers/schedule/blueprints"),
    remove: () => import("./commands/handlers/schedule/remove"),
    run: () => import("./commands/handlers/schedule/run"),
    logs: () => import("./commands/handlers/schedule/logs"),
    enable: () => import("./commands/handlers/schedule/enable"),
    disable: () => import("./commands/handlers/schedule/disable"),
  },
  service: {
    start: () => import("./commands/handlers/service/start"),
    restart: () => import("./commands/handlers/service/restart"),
    status: () => import("./commands/handlers/service/status"),
    stop: () => import("./commands/handlers/service/stop"),
    get: () => import("./commands/handlers/service/get"),
    set: () => import("./commands/handlers/service/set"),
    unset: () => import("./commands/handlers/service/unset"),
  },
  browser: {
    login: {
      add: () => import("./commands/handlers/browser/login/add"),
      list: () => import("./commands/handlers/browser/login/list"),
      remove: () => import("./commands/handlers/browser/login/remove"),
    },
  },
  worktree: () => import("./commands/handlers/worktree"),
  serve: () => import("./commands/handlers/serve"),
})

Effect.gen(function* () {
  yield* Heap.listen
  yield* CpuProfile.listen
  yield* ShutdownDeadline.install()
  // Shell and tool children outlive the CLI unless they are stopped on the way out. Signals already reach this
  // teardown through ShutdownDeadline and runMain, so no separate signal handler is installed here.
  yield* Effect.addFinalizer(() => Effect.promise(() => ChildRegistry.terminateAll()))
  // runMain reports every signal interruption as 130; remember a SIGTERM so the exit code is 143.
  process.once("SIGTERM", () => {
    terminated = true
  })
  const runFork = Effect.runForkWith(yield* Effect.context<never>())
  const uncaughtException = (cause: Error, origin: "uncaughtException" | "unhandledRejection") => {
    runFork(Effect.logError("uncaught exception", { cause, origin }))
  }
  const unhandledRejection = (cause: unknown) => {
    runFork(Effect.logError("unhandled rejection", { cause }))
  }
  process.on("uncaughtException", uncaughtException)
  process.on("unhandledRejection", unhandledRejection)
  yield* Effect.addFinalizer(() =>
    Effect.sync(() => {
      process.off("uncaughtException", uncaughtException)
      process.off("unhandledRejection", unhandledRejection)
    }),
  )
  // A key typed into the prompt or an argument must not reach the log either.
  const { Redact } = yield* Effect.promise(() => import("@yukioshi/core/redact"))
  const maskedArgs = loggedArgs.map((arg) => Redact.mask(arg))
  yield* Effect.logInfo("cli starting", {
    version: YUKIOSHI_VERSION,
    channel: YUKIOSHI_CHANNEL,
    local: YUKIOSHI_LOCAL,
    args: maskedArgs,
  })
  return yield* Runtime.run(Commands, Handlers, { version: YUKIOSHI_VERSION })
}).pipe(
  Effect.catchCause((cause) =>
    Effect.promise(() => import("@yukioshi/core/redact")).pipe(
      Effect.flatMap(({ Redact }) =>
        Effect.logError("cli process failed", { cause, args: loggedArgs.map((arg) => Redact.mask(arg)) }),
      ),
      Effect.andThen(Effect.failCause(cause)),
    ),
  ),
  Effect.annotateLogs({ role: "cli" }),
  Effect.provide(Config.layer),
  Effect.provide(Updater.layer),
  Effect.provide(
    LayerNode.compile(LayerNode.group([Global.node, AppProcess.node, Npm.node, EffectFlock.node]), {
      replacements: [
        Global.node.replace(
          Global.layerWith(process.env.YUKIOSHI_CONFIG_DIR ? { config: process.env.YUKIOSHI_CONFIG_DIR } : {}),
        ),
      ],
    }),
  ),
  Effect.provide(
    Observability.layer({
      endpoint: process.env.OTEL_EXPORTER_OTLP_ENDPOINT,
      headers: process.env.OTEL_EXPORTER_OTLP_HEADERS,
      client: process.env.YUKIOSHI_CLIENT ?? YUKIOSHI_ARTIFACT,
      version: YUKIOSHI_VERSION,
      channel: YUKIOSHI_CHANNEL,
    }),
  ),
  Effect.provide(NodeServices.layer),
  Effect.scoped,
  // runMain's default reporter logs the fatal cause to stdout. Write it to stderr instead: the
  // desktop and `Service.ensure` only capture stderr from `serve --service`, so this is the only
  // channel through which a startup failure's reason reaches the user.
  Effect.tapCause((cause) =>
    // The formatter redacts with Core, so it loads here, on the failure path only.
    Effect.promise(async () => {
      if (Cause.hasInterruptsOnly(cause)) return
      if (!getErrorReported(Cause.squash(cause))) return
      const { debugRequested, formatFatalError } = await import("./util/fatal-error")
      process.stderr.write(formatFatalError(cause, debugRequested(process.argv)) + "\n")
    }),
  ),
  NodeRuntime.runMain({
    disableErrorReporting: true,
    teardown: (exit) =>
      defaultTeardown(exit, (code) => {
        // Commands report failures through process.exitCode.
        const status = code === 0 ? (process.exitCode ?? 0) : code === 130 && terminated ? 143 : code
        // process.exit drops output still queued for a pipe; ending the streams waits for it.
        void Promise.all(
          [process.stdout, process.stderr].map((stream) => new Promise<void>((resolve) => stream.end(() => resolve()))),
        ).then(() => process.exit(status))
      }),
  }),
)
