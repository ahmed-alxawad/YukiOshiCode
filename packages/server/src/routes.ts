import { Database } from "@yukioshi/core/database/database"
import { V1Migration } from "@yukioshi/core/database/v1-migration"
import { App } from "@yukioshi/core/app"
import { CodeModeApi } from "@yukioshi/core/codemode/api"
import { ServerHandoff } from "@yukioshi/core/codemode/handoff-signal"
import { CodeModeSnapshotFile } from "@yukioshi/core/codemode/snapshot-file"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Node } from "@yukioshi/util/effect/app-node"
import { fetchLayer, httpClient, httpFetch } from "@yukioshi/util/effect/app-node-platform"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Bus } from "@yukioshi/core/bus"
import { EventLogger } from "@yukioshi/core/event-logger"
import { FileSystemSearch } from "@yukioshi/core/filesystem/search"
import { Credential } from "@yukioshi/core/credential"
import { Config } from "@yukioshi/core/config"
import { PermissionSaved } from "@yukioshi/core/permission/saved"
import { BrowserTunnelGateway } from "@yukioshi/core/experimental/browser-tunnel"
import { PtyTicket } from "@yukioshi/core/pty/ticket"
import { PersistentPty } from "@yukioshi/core/persistent-pty"
import { Project } from "@yukioshi/core/project"
import { BlobStore } from "@yukioshi/core/blob-store"
import { VideoGeneration } from "@yukioshi/core/video-generation"
import { Worktree } from "@yukioshi/core/worktree"
import { Session } from "@yukioshi/core/session"
import { Instance } from "@yukioshi/core/instance/service"
import { SessionAsset } from "@yukioshi/core/session/asset"
import { SessionTransfer } from "@yukioshi/core/session/transfer"
import { InstructionEntry } from "@yukioshi/core/session/instruction-entry"
import { ShellSelect } from "@yukioshi/core/shell/select"
import { Shell } from "@yukioshi/core/shell"
import { Job } from "@yukioshi/core/job"
import { KV } from "@yukioshi/core/kv"
import { Mcp } from "@yukioshi/core/mcp/index"
import { Global } from "@yukioshi/util/global"
import { FSUtil } from "@yukioshi/util/fs-util"
import { InstructionDiscovery } from "@yukioshi/core/instruction-discovery"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { LocationActivity } from "@yukioshi/core/location-activity"
import { Identity } from "@yukioshi/core/machine/identity"
import { Machines } from "@yukioshi/core/machine/machines"
import { SessionSearchBuild } from "@yukioshi/core/session/search-build"
import { ModelsDev } from "@yukioshi/core/models-dev"
import { SessionRestart } from "@yukioshi/core/session/execution/restart"
import { Automation } from "@yukioshi/core/automation"
import { PluginUpdate } from "@yukioshi/core/plugin/update"
import { SdkPlugins } from "@yukioshi/core/plugin/sdk"
import { WellKnown } from "@yukioshi/core/wellknown"
import { PushList } from "@yukioshi/core/push/list"
import { PushSender } from "@yukioshi/core/push/sender"
import { PushWatcher } from "@yukioshi/core/push/watcher"
import { Workspace } from "@yukioshi/core/workspace"
import { Environments } from "@yukioshi/core/environments"
import { WorkspaceConnector } from "@yukioshi/core/environment/workspace-connector"
import { Watcher } from "@yukioshi/core/filesystem/watcher"
import { FileWatch } from "@yukioshi/core/filesystem/file-watch"
import { HttpEffect, HttpRouter, UrlParams } from "effect/http"
import { HttpApiBuilder } from "effect/http-api"
import { Context, Effect, Layer, Option } from "effect"
import { Base64 } from "effect/encoding"
import { Api } from "./api"
import { ServerAuth } from "./auth"
import { SpaceStore } from "./space-store"
import { CorsConfig } from "./cors"
import { handlers } from "./handlers"
import { MachinesFlag } from "./handlers/machine"
import { authorizationLayer } from "./middleware/authorization"
import { schemaErrorLayer } from "./middleware/schema-error"
import { defectResponseLayer } from "./middleware/defect-response"
import { hostGuardLayer } from "./middleware/host-guard"
import { originGuardLayer } from "./middleware/origin-guard"
import { ServerPairing } from "./pairing"
import { RemoteAccess } from "./remote-access"
import { layer as TriggerRoute } from "./handlers/trigger"
import { layer as globalHealthRoute } from "./handlers/global-health"
import { layer } from "./location"
import { formLocationLayer } from "./middleware/form-location"
import { sessionLocationLayer } from "./middleware/session-location"
import { ServerInfo } from "./server-info"
import { REDACTED_URL_PARAMS } from "./request-tracing"
import type { EmbeddedRoutesOptions, ServerOptions } from "./options"

const applicationServiceNodes = [
  App.node,
  CodeModeApi.node,
  ServerHandoff.node,
  // Read by the persistent PTY handoff, which saves running Code Mode scripts before the server stops.
  CodeModeSnapshotFile.node,
  Global.node,
  FSUtil.node,
  Database.node,
  KV.node,
  Bus.node,
  // Before the jobs and sessions, so they are released after them: a shutdown's interrupted shell calls and jobs
  // still reach the daemon to stop their commands, and a command being created never falls back to spawning.
  PersistentPty.node,
  // Daemon-run shell commands belong to the server, so a Location closing never takes them down.
  Shell.daemonNode,
  EventLogger.node,
  httpClient,
  Job.node,
  Project.node,
  Project.sweepNode,
  Worktree.node,
  // Behind `POST /api/model/refresh`.
  ModelsDev.node,
  Session.node,
  Instance.node,
  SessionTransfer.node,
  SessionAsset.node,
  InstructionEntry.node,
  SdkPlugins.node,
  PluginUpdate.node,
  PermissionSaved.node,
  PtyTicket.node,
  BrowserTunnelGateway.node,
  Credential.node,
  WellKnown.node,
  ServerPairing.node,
  SpaceStore.node,
  LocationServiceMap.node,
  LocationActivity.node,
  SessionRestart.node,
  Automation.node,
  // Read by the blob route.
  BlobStore.node,
  // Started with the server, so its leader election and polling resume jobs even before anyone calls the video API.
  VideoGeneration.node,
  SessionSearchBuild.node,
  Workspace.node,
  // Where the machine file routes find a workspace's files.
  Environments.node,
  // The machine list: where a carrier hands over the workers dialing in from other computers.
  Machines.node,
  MachinesFlag.node,
  // The home's key, which the link's handshake signs with.
  Identity.node,
  FileWatch.node,
  PushList.node,
  PushSender.node,
  PushWatcher.node,
] as const
const applicationServices = LayerNode.group(applicationServiceNodes)

export function createRoutes(
  options: ServerOptions = {},
  serviceURLs: () => ReadonlyArray<string> = () => [],
  overrides: LayerNode.Replacements = [],
) {
  return makeRoutes(options.password ? Option.some(options.password) : Option.none(), options, serviceURLs, overrides)
}

type InstanceNode = LayerNode.Provider<Instance.Service, never, typeof Node.tags.values.global>

/**
 * The routes without a listener: no Basic auth, so the embedder owns access control. A per-Session `Instance`
 * provider goes in `overrides` as `Instance.node.replace(...)`.
 */
export function createEmbeddedRoutes(
  options: EmbeddedRoutesOptions = {},
  overrides: LayerNode.Replacements = [],
  /** @deprecated Pass `Instance.node.replace(instances)` first in `overrides`. Removed in the next minor. */
  instances?: InstanceNode,
) {
  return makeRoutes(
    Option.none(),
    options,
    () => [],
    instances ? [Instance.node.replace(instances), ...overrides] : overrides,
  )
}

function makeRoutes(
  password: Option.Option<string>,
  options: EmbeddedRoutesOptions,
  serviceURLs: () => ReadonlyArray<string>,
  // Runtime-profile replacements (e.g. workerd) applied after the standard set, so later entries win.
  overrides: LayerNode.Replacements,
) {
  const username = options.username ?? "yukioshi"
  const auth = ServerAuth.Config.configLayer({ password, username: options.username })
  // Code Mode `yukioshi://` fetches go straight to this router, set once the router below is built. They carry the
  // server's own credential, added here after the script handed the request over, so the script never sees it.
  const credential = Option.map(password, (value) => `Basic ${Base64.encode(`${username}:${value}`)}`)
  let internal: ((request: Request) => Promise<Response>) | undefined
  const standard: LayerNode.Replacements = [
    CodeModeApi.node.replace(
      Layer.succeed(
        CodeModeApi.Service,
        CodeModeApi.Service.of({
          fetch: (request) =>
            Effect.suspend(() => {
              const handle = internal
              if (!handle) return Effect.fail(new Error("The YukiOshi API is not ready yet."))
              if (Option.isSome(credential)) request.headers.set("authorization", credential.value)
              return Effect.tryPromise({
                try: () => handle(request),
                catch: (error) => (error instanceof Error ? error : new Error(String(error))),
              })
            }),
        }),
      ),
    ),
    Database.node.replace(Database.configured(options.database)),
    WorkspaceConnector.node.replace(Workspace.connectorNode),
    PersistentPty.node.replace(PersistentPty.configured(options.pty)),
    Bus.node.replace(Bus.configured({ persist: options.events?.persist })),
    App.node.replace(App.configured(options.app)),
    ModelsDev.node.replace(ModelsDev.configured(options.models)),
    httpFetch.replace(fetchLayer(options.fetch)),
    Watcher.node.replace(Watcher.configured({ enabled: options.fs?.filewatcher })),
    FileWatch.node.replace(FileWatch.configured({ enabled: options.fs?.filewatcher })),
    FileSystemSearch.node.replace(FileSystemSearch.configured({ fff: options.fs?.fff })),
    Global.node.replace(Global.layerWith(options.config?.directory ? { config: options.config.directory } : {})),
    Config.node.replace(
      Config.configured({
        project: options.config?.project,
        claude: options.config?.claude,
        file: options.config?.file,
        content: options.config?.content,
      }),
    ),
    InstructionDiscovery.node.replace(
      InstructionDiscovery.configured({
        project: options.config?.project,
        claude: options.instructions?.claude,
      }),
    ),
    ShellSelect.node.replace(ShellSelect.configured({ gitbash: options.windows?.gitbash })),
    Mcp.node.replace(
      Mcp.configured({
        clientInfo: {
          name: "opencode",
          version: options.app?.version ?? "unknown",
        },
      }),
    ),
  ]
  const build = (overrides: LayerNode.Replacements) =>
    AppNodeBuilder.build(applicationServices, [...standard, ...overrides])
  const serviceLayer = options.simulation
    ? Layer.unwrap(
        Effect.gen(function* () {
          const { simulationReplacements } = yield* Effect.promise(() => import("@yukioshi/simulation/backend"))
          const simulation = yield* simulationReplacements({ version: App.make(options.app).version })
          return build([...overrides, ...simulation])
        }),
      )
    : build(overrides)
  return serviceLayer.pipe(
    Layer.flatMap((context) => {
      const services = Layer.succeedContext(context)
      const requestServices = Layer.merge(
        Layer.succeedContext(
          Context.pick(
            Database.Service,
            Credential.Service,
            PermissionSaved.Service,
            PluginUpdate.Service,
            Project.Service,
            WellKnown.Service,
          )(context),
        ),
        ServerInfo.layer(serviceURLs, Context.get(context, Global.Service).tmp, options.app),
      )
      const api = HttpApiBuilder.layer(Api, { openapiPath: "/openapi.json" }).pipe(
        Layer.provide(handlers.pipe(Layer.provide(services), Layer.provide(Layer.succeed(CorsConfig, options)))),
        Layer.provide(formLocationLayer),
        Layer.provide(sessionLocationLayer),
        Layer.provide(layer),
        Layer.provide(hostGuardLayer(options)),
        Layer.provide(originGuardLayer(options)),
        Layer.provide(authorizationLayer),
        Layer.provide(schemaErrorLayer),
        Layer.provide(auth),
        HttpRouter.provideRequest(requestServices),
        Layer.merge(defectResponseLayer),
        Layer.merge(RemoteAccess.layer.pipe(Layer.provide(auth))),
        Layer.merge(TriggerRoute.pipe(HttpRouter.provideRequest(services), Layer.provide(services))),
        Layer.merge(globalHealthRoute(options.app?.version ?? "unknown", password, options.username)),
        Layer.provideMerge(services),
        // MCP server names are path parameters, and clients name servers longer than find-my-way's default 100 characters.
        Layer.provideMerge(
          HttpRouter.layer.pipe(Layer.provide(Layer.succeed(HttpRouter.RouterConfig)({ maxParamLength: 512 }))),
        ),
        // In the built context, so handlers served from it (workerd, embedders) redact credentials in logged URLs.
        Layer.provideMerge(Layer.succeed(UrlParams.CurrentRedactedNames, REDACTED_URL_PARAMS)),
        Layer.tap((context) =>
          Effect.sync(() => {
            internal = Context.get(context, HttpRouter.HttpRouter)
              .asHttpEffect()
              .pipe(HttpEffect.toWebHandlerWith(context))
          }),
        ),
      )
      return Layer.merge(api, V1Migration.layer.pipe(Layer.provide(services)))
    }),
  )
}
