export * as LSP from "./lsp.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { LspEvent } from "@yukioshi/schema/lsp-event"
import { Global } from "@yukioshi/util/global"
import { Npm } from "@yukioshi/util/npm"
import { isFile, isInside, findRoot, type Info as ServerInfo } from "./lsp/server.js"
import { mayRun, mayStart, plan, resolveSetting } from "./lsp/settings.js"
import { Context, Effect, Layer } from "effect"
import path from "node:path"
import { Bus } from "./bus.js"
import { Config } from "./config.js"
import { Flag } from "./flag.js"
import { Location } from "./location.js"
import { ProjectTrust } from "./project/trust.js"
import { which } from "./util/which.js"
import * as Client from "./lsp/client.js"
import { typescriptInitialization } from "./lsp/tsserver.js"
import { report } from "./lsp/diagnostic.js"
import { downloadable, downloadDisabled, install } from "./lsp/install.js"

export { mayRun, mayStart, plan, report, resolveSetting }
export type Diagnostic = Client.Diagnostic

export interface Status {
  readonly id: string
  readonly root: string
  /** `unavailable`: the server is not installed and could not be downloaded; `message` says why. */
  readonly status: "connected" | "unavailable"
  readonly message?: string
}

export interface Interface {
  /** True when a language server can serve the file, starting one if needed. Files outside the project never qualify. */
  readonly hasClients: (file: string) => Effect.Effect<boolean>
  /** True when the settings enable at least one language server for this project (trust applied). */
  readonly enabled: () => Effect.Effect<boolean>
  /** Syncs the file's current text to its servers. With `wait`, returns once diagnostics arrive or the wait runs out. */
  readonly touchFile: (file: string, wait?: boolean) => Effect.Effect<void>
  /** Diagnostics for one file, or for every file the servers reported on. */
  readonly diagnostics: (file?: string) => Effect.Effect<Record<string, Diagnostic[]>>
  /** Sends a request to every server for the file and returns the non-empty answers. */
  readonly request: (file: string, method: string, params: unknown) => Effect.Effect<unknown[]>
  readonly status: () => Effect.Effect<Status[]>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/LSP") {}

// How long a trust answer is reused, so that a file touch does not read the trust store every time.
const TRUST_TTL_MS = 5_000

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const flags = yield* Flag.Service
    const global = yield* Global.Service
    const npm = yield* Npm.Service
    const location = yield* Location.Service
    const bus = yield* Bus.Service
    const project = location.project.directory

    const clients: Client.Info[] = []
    const broken = new Set<string>()
    // Why a server did not start, keyed like `broken`. Shown in the status; a failed download is a notice, not an error.
    const notices = new Map<string, string>()
    const spawning = new Map<string, Promise<Client.Info | undefined>>()
    let trust: { at: number; trusted: boolean } | undefined
    let seenTrusted: boolean | undefined

    const isTrusted = async () => {
      const now = Date.now()
      if (trust && now - trust.at < TRUST_TTL_MS) return trust.trusted
      const root = await ProjectTrust.canonical(project).catch(() => undefined)
      const trusted = root !== undefined && (await ProjectTrust.status(root, global.state)) === "trusted"
      trust = { at: now, trusted }
      return trusted
    }

    const start = async (server: ServerInfo, root: string, trusted: boolean) => {
      if (!mayStart(server, trusted)) return undefined
      const key = `${server.id}\0${root}`
      const command = [...server.command]
      // The app's own bin folder is searched too: a server downloaded earlier is found there, not downloaded again.
      let found: string | undefined =
        which(command[0]!, { ...process.env, ...server.env } as NodeJS.ProcessEnv, global.bin) ?? undefined
      if (!found && trusted && downloadable(server) && !downloadDisabled()) {
        // Downloads only for a trusted project: the install writes into the app's own folders, but the server it
        // produces is started on the project's files, so the user has to trust the project first.
        found = await install(server, { npm, bin: global.bin }).catch((error: unknown) => {
          notices.set(key, `could not download ${server.id}: ${error instanceof Error ? error.message : String(error)}`)
          return undefined
        })
        if (!found && !notices.has(key)) notices.set(key, `${server.id} is not installed and could not be downloaded`)
      }
      if (!found) return undefined
      if (!mayRun(found, project, trusted)) return undefined
      // typescript-language-server loads the workspace's typescript, which is project code: an untrusted project gets
      // this app's own copy instead, and no server when that copy is not installed.
      const initialization =
        server.id === "typescript" ? typescriptInitialization(server.initialization, trusted) : server.initialization
      if (server.id === "typescript" && initialization === undefined) {
        notices.set(
          key,
          "typescript is not started in an untrusted project: the app has no typescript of its own. Trusting the project starts it.",
        )
        return undefined
      }
      command[0] = found
      return Client.create({
        serverID: server.id,
        command,
        env: server.env,
        initialization,
        root,
      }).catch(() => undefined)
    }

    const getClients = Effect.fnUntraced(function* (file: string) {
      const abs = path.resolve(file)
      if (!isInside(abs, project) || !isFile(abs)) return [] as Client.Info[]
      const entries = yield* config.entries()
      const trusted = yield* Effect.promise(isTrusted)
      // A refused start is remembered only for one trust state: when the trust changes, the servers are asked again,
      // and a server that trust no longer allows is not used, even if it runs already.
      if (seenTrusted !== undefined && seenTrusted !== trusted) {
        broken.clear()
        notices.clear()
      }
      seenTrusted = trusted
      const servers = plan(resolveSetting(entries, project, trusted), { ty: yield* flags.enabled("lsp_ty") })
      const ext = path.extname(abs).toLowerCase()
      const result: Client.Info[] = []
      for (const server of servers) {
        if (!server.extensions.includes(ext) || !mayStart(server, trusted)) continue
        const root = findRoot(abs, server.markers, project)
        const key = `${server.id}\0${root}`
        if (broken.has(key)) continue
        const live = clients.find((item) => item.serverID === server.id && item.root === root && item.alive())
        if (live) {
          result.push(live)
          continue
        }
        const inflight = spawning.get(key)
        if (inflight) {
          const client = yield* Effect.promise(() => inflight)
          if (client) result.push(client)
          continue
        }
        const pending = start(server, root, trusted).then((client) => {
          spawning.delete(key)
          if (client) {
            clients.push(client)
            notices.delete(key)
          } else broken.add(key)
          return client
        })
        spawning.set(key, pending)
        const client = yield* Effect.promise(() => pending)
        yield* bus.publish(LspEvent.Updated, {})
        if (client) result.push(client)
      }
      return result
    })

    yield* Effect.addFinalizer(() =>
      Effect.promise(async () => {
        await Promise.all(clients.map((client) => client.shutdown().catch(() => undefined)))
        clients.length = 0
      }),
    )

    const hasClients = Effect.fn("LSP.hasClients")(function* (file: string) {
      return (yield* getClients(file)).length > 0
    })

    const touchFile = Effect.fn("LSP.touchFile")(function* (file: string, wait = false) {
      const found = yield* getClients(file)
      yield* Effect.promise(() =>
        Promise.all(found.map((client) => client.touch(file, wait).catch(() => undefined))),
      )
    })

    const diagnostics = Effect.fn("LSP.diagnostics")(function* (file?: string) {
      const merged: Record<string, Diagnostic[]> = {}
      for (const client of clients) {
        for (const [name, list] of Object.entries(client.diagnostics())) {
          if (file !== undefined && path.resolve(name) !== path.resolve(file)) continue
          merged[name] = [...(merged[name] ?? []), ...list]
        }
      }
      return merged
    })

    const request = Effect.fn("LSP.request")(function* (file: string, method: string, params: unknown) {
      const found = yield* getClients(file)
      const answers = yield* Effect.promise(() =>
        Promise.all(found.map((client) => client.request(method, params).catch(() => null))),
      )
      return answers.filter((answer) => answer !== null && answer !== undefined)
    })

    const status = Effect.fn("LSP.status")(function* () {
      const connected: Status[] = clients
        .filter((client) => client.alive())
        .map((client) => ({ id: client.serverID, root: client.root, status: "connected" as const }))
      const failed: Status[] = [...notices].map(([key, message]) => {
        const [id, root = ""] = key.split("\0")
        return { id: id!, root, status: "unavailable" as const, message }
      })
      return [...connected, ...failed]
    })

    const enabled = Effect.fn("LSP.enabled")(function* () {
      const entries = yield* config.entries()
      const trusted = yield* Effect.promise(isTrusted)
      return plan(resolveSetting(entries, project, trusted), { ty: yield* flags.enabled("lsp_ty") }).length > 0
    })

    return Service.of({ hasClients, touchFile, diagnostics, request, status, enabled })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Config.node, Flag.node, Location.node, Global.node, Npm.node, Bus.node],
})
