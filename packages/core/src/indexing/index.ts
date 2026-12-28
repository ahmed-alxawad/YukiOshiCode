// The engine is loaded on first use, so that the embedder SDKs, LanceDB and tree-sitter stay off the startup path.
import { createHash } from "node:crypto"
import path from "node:path"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { httpClient } from "@yukioshi/util/effect/app-node-platform"
import { Global } from "@yukioshi/util/global"
import { openOptions, refusedRoot, type IndexingConfig, type OpenOptions } from "@yukioshi/code-search/config"
import { Context, Effect, Layer, Semaphore } from "effect"
import { HttpClient } from "effect/http"
import { TuiEvent } from "@yukioshi/schema/tui-event"
import { Bus } from "../bus.js"
import loadWatcherBinding from "../filesystem/watcher-binding.js"
import { Config } from "../config.js"
import { Location } from "../location.js"
import * as Assets from "./assets.js"
import bundled from "./assets-bundled.js"
import { IndexingSettings } from "./settings.js"

export type State = "disabled" | "standby" | "indexing" | "indexed" | "error"

export interface Status {
  readonly state: State
  readonly message: string
  readonly processedFiles: number
  readonly totalFiles: number
}

export interface Hit {
  readonly path: string
  readonly startLine: number
  readonly endLine: number
  readonly text: string
  readonly score: number
}

export class ConfigError extends Error {
  readonly _tag = "Indexing.ConfigError"
}

export class EngineError extends Error {
  readonly _tag = "Indexing.EngineError"
}

export interface Interface {
  /**
   * Searches the project index. The first call starts indexing in the background when the feature is on and
   * configured; it does not wait for the scan. Returns the state the search ran in, so the caller can tell the
   * person why results may be missing.
   */
  readonly search: (input: {
    location: Location.Info
    query: string
    limit: number
  }) => Effect.Effect<{ status: Status; hits: Hit[] }, ConfigError | EngineError>
  /** Reads the state only. It never starts indexing, so opening a status view sends no code to an embedder. */
  readonly status: (input: { location: Location.Info }) => Effect.Effect<Status>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Indexing") {}

type Engine = import("@yukioshi/code-search").CodeSearch

interface Open {
  readonly engine: Engine
  readonly fingerprint: string
}

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error))

export const isUnbuilt = (cause: unknown) => /^Table \w+ does not exist$/.test(errorMessage(cause))

const idle = (state: State, message: string): Status => ({ state, message, processedFiles: 0, totalFiles: 0 })

const fromEngine = (current: { state: string; message: string; processedFiles: number; totalFiles: number }): Status => ({
  state: current.state === "indexing" || current.state === "indexed" || current.state === "error" ? current.state : "standby",
  message: current.message ?? "",
  processedFiles: current.processedFiles ?? 0,
  totalFiles: current.totalFiles ?? 0,
})

/** The state of a project from its settings and its open engine, without starting anything. */
export const describeState = (enabled: boolean, configured: { configured: boolean; reason?: string }, open?: Open): Status => {
  if (!enabled) return idle("disabled", "Codebase indexing is off.")
  if (!configured.configured) return idle("standby", configured.reason ?? "Codebase indexing is not configured.")
  if (!open) return idle("standby", "Not started yet. The first code_search call starts it.")
  return fromEngine(open.engine.status())
}

const fingerprintOf = (config: IndexingConfig) => createHash("sha256").update(JSON.stringify(config)).digest("hex")

export const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const global = yield* Global.Service
    const config = yield* Config.Service
    const http = yield* HttpClient.HttpClient
    const bus = yield* Bus.Service
    const opened = new Map<string, Open>()
    // Why opening a project failed, so the status can say so although there is no engine to ask.
    const failed = new Map<string, string>()
    // Opening, legacy cleanup and start are not safe to interleave: the tool and the status route both reach this service.
    const lock = Semaphore.makeUnsafe(1)

    // Non-git projects have worktree "/", so the directory is used instead. "/" itself is never indexed.
    const workspaceFor = (location: Location.Info) => {
      const root = location.project.directory
      return root === "/" ? location.directory : root
    }

    const storageFor = (location: Location.Info, workspace: string) => {
      // One cache per project and workspace, so worktrees of one project never share an index.
      const key = createHash("sha256").update(workspace).digest("hex").slice(0, 16)
      return path.join(global.data, "indexing", location.project.id, key)
    }

    const close = (item: Open) =>
      Effect.tryPromise(() => item.engine.dispose()).pipe(
        Effect.catch((error) => Effect.logWarning("Code search could not be closed", error)),
      )

    yield* Effect.addFinalizer(() =>
      Effect.suspend(() => {
        const all = [...opened.values()]
        opened.clear()
        return Effect.forEach(all, close, { discard: true })
      }),
    )

    // A built program gets code search's files here; run from source, `bundled` is unset and they are in node_modules.
    let ready = false
    const prepare = Effect.fnUntraced(function* (store: string) {
      if (!bundled || ready) return
      if (store === "lancedb" && !bundled.files.some((file) => file.name.endsWith(".node")))
        return yield* Effect.fail(
          new EngineError("LanceDB has no build for Intel Macs. Set indexing.vectorStore to qdrant to use code search."),
        )
      const files = yield* Assets.ensure({
        asset: bundled,
        data: global.data,
        http,
        notify: (message) =>
          Effect.logInfo(message).pipe(
            Effect.andThen(
              bus.publish(TuiEvent.ToastShow, { title: "Code search", message, variant: "info", duration: 15_000 }),
            ),
            Effect.asVoid,
          ),
      }).pipe(Effect.mapError((error) => new EngineError(error.message)))
      const { useCodeSearchFiles } = yield* Effect.tryPromise({
        try: () => import("@yukioshi/code-search/files"),
        catch: (cause) => new EngineError(errorMessage(cause)),
      })
      useCodeSearchFiles(files)
      ready = true
    })

    // The index of the old code search has another layout. What lies in this program's own data folder is deleted
    // and rebuilt, which sends the code to the embedding provider again; anything else is only named.
    const replaceLegacy = Effect.fnUntraced(function* (
      location: Location.Info,
      workspace: string,
      indexing: IndexingConfig,
    ) {
      const legacy = yield* Effect.tryPromise({
        try: () => import("@yukioshi/code-search/legacy"),
        catch: (cause) => new EngineError(errorMessage(cause)),
      })
      const target = {
        workspace,
        dataDirectory: global.data,
        storageDir: storageFor(location, workspace),
        lancedbDirectory: indexing.lancedb?.directory,
        qdrant: indexing.vectorStore === "qdrant",
      }
      const warn = (message: string) =>
        Effect.logWarning(message).pipe(
          Effect.andThen(
            bus.publish(TuiEvent.ToastShow, { title: "Code search", message, variant: "warning", duration: 15_000 }),
          ),
        )
      const found = yield* Effect.tryPromise({
        try: () => legacy.findLegacyIndex(target),
        catch: (cause) => new EngineError(errorMessage(cause)),
      })
      if (found.removable.length > 0) {
        yield* warn(
          "The old code search index is deleted and rebuilt. This sends your code to the configured embedding provider again and may cost money.",
        )
        yield* Effect.tryPromise({
          try: () => legacy.removeLegacyIndex(target),
          catch: (cause) => new EngineError(errorMessage(cause)),
        })
      }
      if (found.kept.length > 0) {
        yield* warn(
          `Old code search data was left in place; delete it yourself if you no longer need it: ${found.kept.join(", ")}`,
        )
      }
    })

    const openFor = Effect.fnUntraced(function* (
      location: Location.Info,
      workspace: string,
      indexing: IndexingConfig,
      options: OpenOptions,
      fingerprint: string,
    ) {
      const existing = opened.get(workspace)
      if (existing && existing.fingerprint === fingerprint) return existing
      // The config changed: the old engine is stopped and the project is reopened with the new settings.
      if (existing) {
        opened.delete(workspace)
        yield* close(existing)
      }
      const engineModule = yield* Effect.tryPromise({
        try: () => import("@yukioshi/code-search"),
        catch: (cause) => new EngineError(errorMessage(cause)),
      })
      // The same native watcher as the rest of the program, which the build knows how to include.
      engineModule.useWatcherBinding(loadWatcherBinding)
      const engine = yield* Effect.tryPromise({
        try: () =>
          engineModule.yukiOshiSearch({ ...options, root: workspace, storageDir: storageFor(location, workspace) }),
        catch: (cause) => new EngineError(errorMessage(cause)),
      })
      const item: Open = { engine, fingerprint }
      opened.set(workspace, item)
      return item
    })

    const search = Effect.fn("Indexing.search")(function* (input: {
      location: Location.Info
      query: string
      limit: number
    }) {
      const { enabled, config: indexing, error } = IndexingSettings.read(yield* config.entries())
      if (error !== undefined || indexing === undefined) {
        return yield* Effect.fail(new ConfigError(`Invalid indexing config: ${error ?? "unreadable"}`))
      }
      const configured = openOptions(indexing)
      if (!enabled || !configured.configured) {
        return { status: describeState(enabled, configured), hits: [] }
      }
      const refused = refusedRoot(workspaceFor(input.location))
      if (refused !== undefined) return { status: idle("standby", refused), hits: [] }
      return yield* lock.withPermit(
        Effect.gen(function* () {
          yield* prepare(indexing.vectorStore ?? "lancedb")
          const workspace = workspaceFor(input.location)
          const fingerprint = fingerprintOf(indexing)
          let item = opened.get(workspace)
          if (!item || item.fingerprint !== fingerprint) {
            if (!item) yield* replaceLegacy(input.location, workspace, indexing)
            item = yield* openFor(input.location, workspace, indexing, configured.options, fingerprint).pipe(
              Effect.tapError((error) => Effect.sync(() => failed.set(workspace, error.message))),
            )
            failed.delete(workspace)
          }
          const before = item.engine.status().state
          // Also after a failure: it may have been temporary. The scan runs on its own and reports in the status.
          if (before === "standby" || before === "error") {
            void item.engine.start().catch((cause: unknown) => console.warn("Code search indexing failed", cause))
          }
          const status = describeState(true, configured, item)
          if (status.state === "standby" || status.state === "error") return { status, hits: [] }
          const hits = yield* Effect.tryPromise({
            // During the first scan the store has no table yet: nothing to find, not a failure.
            try: () =>
              item.engine.search(input.query, input.limit).catch((cause: unknown) => {
                if (status.state === "indexing" && isUnbuilt(cause)) return []
                throw cause
              }),
            catch: (cause) => new EngineError(errorMessage(cause)),
          })
          return { status, hits: hits.slice(0, input.limit) }
        }),
      )
    })

    const status = Effect.fn("Indexing.status")(function* (input: { location: Location.Info }) {
      const { enabled, config: indexing, error } = IndexingSettings.read(yield* config.entries())
      if (error !== undefined || indexing === undefined) {
        return idle("error", `Invalid indexing config: ${error ?? "unreadable"}`)
      }
      const workspace = workspaceFor(input.location)
      const configured = openOptions(indexing)
      const refused = enabled ? refusedRoot(workspace) : undefined
      if (refused !== undefined) return idle("standby", refused)
      const failure = failed.get(workspace)
      if (enabled && configured.configured && failure !== undefined) return idle("error", failure)
      return describeState(enabled, configured, opened.get(workspace))
    })

    return Service.of({ search, status })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Config.node, Global.node, Location.node, Bus.node, httpClient],
})

export * as Indexing from "./index.js"
export * as IndexingSettings from "./settings.js"
