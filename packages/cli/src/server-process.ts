export * as ServerProcess from "./server-process"

import { NodeServices } from "@effect/platform-node"
import { Service } from "@yukioshi/client/effect/service"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Program as BackgroundProgram } from "@yukioshi/core/background-agents/backend"
import { Program as BrowserProgram } from "@yukioshi/core/browser-control/program"
import { browserProgram } from "./browser-program"
import { backendProgram } from "./agents/program"
import { Global } from "@yukioshi/util/global"
import { YUKIOSHI_ARTIFACT, YUKIOSHI_CHANNEL, YUKIOSHI_VERSION } from "./version"
import { AppProcess } from "@yukioshi/util/process"
import { randomBytes, randomUUID } from "node:crypto"
import { Effect, FileSystem, Option, Redacted, Schema } from "effect"
import { PersistentPty } from "@yukioshi/schema/persistent-pty"
import { HttpServer } from "effect/http"
import { NetAddress } from "effect/net"
import { Env } from "./env"
import { PortOwner } from "./services/port-owner"
import { ServiceConfig } from "./services/service-config"
import { RetainedImage } from "./services/retained-image"
import { ServiceRegistration } from "./services/service-registration"
import { RemoteTunnel } from "./services/remote-tunnel"
import { WebUi } from "./services/web-ui"
import { Mdns } from "./services/mdns"
import { databasePath } from "./database-path"

export type Mode = "default" | "service" | "stdio"

export type Options = {
  readonly mode: Mode
  readonly hostname?: string
  readonly port?: number
  readonly cors?: readonly string[]
  /** Set to announce the server in the local network. */
  readonly mdns?: { readonly domain?: string }
}

// The process effect lives until server shutdown; tracing it would parent every request to one process-lifetime trace.
export const run = Effect.fnUntraced(function* (options: Options) {
  return yield* processEffect(options).pipe(
    Effect.provide(
      LayerNode.compile(LayerNode.group([Global.node, AppProcess.node]), {
        replacements: [
          Global.node.replace(
            Global.layerWith(process.env.YUKIOSHI_CONFIG_DIR ? { config: process.env.YUKIOSHI_CONFIG_DIR } : {}),
          ),
        ],
      }),
    ),
    Effect.provide(NodeServices.layer),
    Effect.provideService(BackgroundProgram, backendProgram()),
    Effect.provideService(BrowserProgram, browserProgram()),
  )
})

const processEffect = Effect.fnUntraced(function* (options: Options) {
  const inherited = process.env.YUKIOSHI_PTY_HANDOFF
  delete process.env.YUKIOSHI_PTY_HANDOFF
  const handoff =
    inherited === undefined
      ? undefined
      : yield* Schema.decodeUnknownEffect(Schema.fromJsonString(PersistentPty.Handoff))(inherited).pipe(
          Effect.catch(() =>
            Effect.logWarning("Ignoring invalid PTY restart handoff; persistent terminals will start fresh").pipe(
              Effect.as(undefined),
            ),
          ),
        )
  const global = yield* Global.Service
  // A sandbox may deny $HOME; the service then keeps the cwd it was launched from.
  if (options.mode === "service")
    yield* Effect.try(() => process.chdir(global.home)).pipe(
      Effect.catch((cause) => Effect.logWarning("failed to change service directory to home", { cause })),
    )
  return yield* Effect.scoped(
    Effect.gen(function* () {
      const foreground = options.mode === "default"
      const registrationFile = options.mode === "service" ? yield* ServiceConfig.registrationFile() : undefined
      const config = options.mode === "service" ? yield* ServiceConfig.read() : {}
      const hostname = options.hostname ?? config.hostname ?? (options.mdns ? "0.0.0.0" : "127.0.0.1")
      const chosenPort = options.port ?? config.port
      const port = chosenPort ?? (options.mode === "service" ? ServiceConfig.defaultPort() : undefined)
      // Another person on this computer may hold the default port. A port the user chose is never replaced.
      const fallbacks =
        registrationFile !== undefined && chosenPort === undefined ? ServiceConfig.fallbackPorts(registrationFile) : []
      const findIncumbent =
        registrationFile !== undefined && port !== undefined
          ? incumbentOn(registrationFile, hostname, port, fallbacks)
          : undefined
      if (findIncumbent !== undefined && (yield* findIncumbent) !== undefined) return
      // Older Desktop builds launch the service without its saved environment. This covers variables read at runtime;
      // startup-only ones such as NODE_EXTRA_CA_CERTS must already be in the spawn environment.
      Object.assign(process.env, ServiceConfig.processEnv(config.env))
      // Keep a package-manager or curl install replaceable while the service runs; Desktop updates its own copy.
      if (options.mode === "service" && process.platform === "win32" && RetainedImage.installed(global.home))
        yield* RetainedImage.retain(global.cache, "service")
      const { start } = yield* Effect.promise(() => import("@yukioshi/server/process"))
      const environmentPassword = yield* Env.password
      const environmentUsername = yield* Env.username
      // Keep the lease credential out of the environment inherited by tools.
      if (options.mode === "stdio") {
        delete process.env.YUKIOSHI_PASSWORD
        delete process.env.YUKIOSHI_SERVER_PASSWORD
      }
      const password =
        options.mode === "service"
          ? config.password || randomBytes(32).toString("base64url")
          : environmentPassword
            ? Redacted.value(environmentPassword)
            : randomBytes(32).toString("base64url")
      if (!password) return yield* Effect.fail(new Error("Missing server password"))
      const instanceID = randomUUID()
      const transform = yield* WebUi.handler()
      const remote = { urls: [] as ReadonlyArray<string> }
      const launch = (port: number | undefined) =>
        start(
          {
            app: {
              name: process.env.YUKIOSHI_CLIENT ?? YUKIOSHI_ARTIFACT,
              version: YUKIOSHI_VERSION,
              channel: YUKIOSHI_CHANNEL,
            },
            hostname,
            port,
            cors: options.cors ?? config.cors,
            password,
            username: environmentUsername,
            pty: { handoff },
            simulation: truthy(process.env.YUKIOSHI_SIMULATE),
            database: {
              path: databasePath(global.data),
            },
            models: {
              url: process.env.YUKIOSHI_MODELS_URL,
              file: process.env.YUKIOSHI_MODELS_PATH,
              fetch: !truthy(process.env.YUKIOSHI_DISABLE_MODELS_FETCH),
            },
            config: {
              directory: process.env.YUKIOSHI_CONFIG_DIR,
              project: !truthy(
                process.env.YUKIOSHI_CONFIG_PROJECT_DISABLE ?? process.env.YUKIOSHI_DISABLE_PROJECT_CONFIG,
              ),
              // Config reads .claude only for skills; CLAUDE.md is gated under instructions.
              claude: !(
                truthy(process.env.YUKIOSHI_DISABLE_CLAUDE_CODE) ||
                truthy(process.env.YUKIOSHI_DISABLE_CLAUDE_CODE_SKILLS)
              ),
              file: process.env.YUKIOSHI_CONFIG,
              content: process.env.YUKIOSHI_CONFIG_CONTENT,
            },
            instructions: {
              claude: !(
                truthy(process.env.YUKIOSHI_DISABLE_CLAUDE_CODE) ||
                truthy(process.env.YUKIOSHI_DISABLE_CLAUDE_CODE_PROMPT)
              ),
            },
            windows: {
              gitbash: process.env.YUKIOSHI_GIT_BASH_PATH,
            },
            fs: {
              filewatcher: !truthy(process.env.YUKIOSHI_DISABLE_FILEWATCHER),
              fff:
                process.env.YUKIOSHI_DISABLE_FFF === undefined
                  ? process.platform !== "win32"
                  : !truthy(process.env.YUKIOSHI_DISABLE_FFF),
            },
          },
          registrationFile === undefined
            ? undefined
            : {
                onListen: (address, shutdown) =>
                  Effect.gen(function* () {
                    if (!config.password) yield* ServiceConfig.password(password)
                    const registrationInterval = process.env.YUKIOSHI_TEST_HOME
                      ? Number(process.env.YUKIOSHI_SERVICE_REGISTRATION_INTERVAL_MS)
                      : Number.NaN
                    return yield* ServiceRegistration.register({
                      address,
                      password,
                      id: instanceID,
                      file: registrationFile,
                      shutdown,
                      checkInterval:
                        Number.isFinite(registrationInterval) && registrationInterval > 0
                          ? registrationInterval
                          : undefined,
                    })
                  }),
              },
          transform,
          () => remote.urls,
        )
      const server = yield* launch(port).pipe(
        Effect.catch((error) => {
          if (findIncumbent === undefined || !addressInUse(error)) return Effect.fail(error)
          return Effect.gen(function* () {
            const bindTimeout = process.env.YUKIOSHI_TEST_HOME
              ? Number(process.env.YUKIOSHI_SERVICE_BIND_TIMEOUT_MS)
              : Number.NaN
            // With a fallback at hand, waiting only has to outlast another start of our own that is about to register.
            const patience = fallbacks.length > 0 ? 3_000 : 15_000
            const deadline = Date.now() + (Number.isFinite(bindTimeout) && bindTimeout > 0 ? bindTimeout : patience)
            while (Date.now() < deadline) {
              const found = yield* findIncumbent.pipe(Effect.timeoutOption(deadline - Date.now()))
              if (Option.isSome(found) && found.value !== undefined) return
              yield* Effect.sleep("100 millis")
              if (Date.now() >= deadline) break
              // Failed binds close their scope; a successful bind may take longer than this window to boot.
              const server = yield* launch(port).pipe(Effect.catchIf(addressInUse, () => Effect.void))
              if (server !== undefined) return server
            }
            for (const fallback of fallbacks) {
              const server = yield* launch(fallback).pipe(Effect.catchIf(addressInUse, () => Effect.void))
              if (server !== undefined) {
                yield* Effect.logWarning("default service port is taken; listening on another one", { port, fallback })
                return server
              }
              // Another start of ours may just have taken this one and not registered yet.
              yield* Effect.sleep("500 millis")
              if ((yield* findIncumbent) !== undefined) return
            }
            const owner = port === undefined ? undefined : yield* PortOwner.describe(port, hostname)
            const range =
              port === undefined || owner !== undefined ? undefined : yield* PortOwner.reserved(port, hostname)
            return yield* Effect.fail(
              new Error(
                range === undefined
                  ? `Managed service port ${port} on ${hostname} is already in use by ${owner ?? "another process"}. ` +
                    PortOwner.remedy(owner)
                  : `Managed service port ${port} on ${hostname} is in a range Windows reserves (${range}). ` +
                    "Configure another port with `yukioshi service set port <port>` and start the service again.",
                { cause: error },
              ),
            )
          })
        }),
      )
      if (server === undefined) return
      if (registrationFile !== undefined && config.remote !== undefined && NetAddress.isInetAddress(server.address)) {
        const bound = NetAddress.formatIp(server.address.address)
        // A wildcard bind also listens on loopback, which is all the tunnel needs to reach.
        const target =
          bound === "0.0.0.0" || bound === "::"
            ? `127.0.0.1:${server.address.port}`
            : NetAddress.formatInet(server.address)
        const denied = yield* server.remoteAccessDenied
        yield* denied !== undefined
          ? Effect.logError(`${denied}; not starting the remote access tunnel`)
          : Effect.forkScoped(
              RemoteTunnel.run({
                route: config.remote.route,
                target,
                onURL: (url) => {
                  remote.urls = url === undefined ? [] : [url]
                },
              }),
            )
      }
      if (options.mdns && NetAddress.isInetAddress(server.address))
        yield* Mdns.publish({ hostname, port: server.address.port, domain: options.mdns.domain })
      const url = HttpServer.formatAddress(server.address)
      console.log(options.mode === "stdio" ? JSON.stringify({ url }) : `server listening on ${url}`)
      if (foreground && !environmentPassword) console.log(`server password ${password}`)
      return yield* options.mode === "service"
        ? server.shutdown
        : options.mode === "stdio"
          ? waitForStdinClose()
          : Effect.never
    }).pipe(Effect.annotateLogs({ role: "server" })),
  )
})

// Our own running service: on a fallback port when the registration names one, otherwise on the usual port. The
// password in that file is never sent to a fallback port this user's service did not register.
const incumbentOn = Effect.fnUntraced(function* (
  file: string,
  hostname: string,
  port: number,
  fallbacks: ReadonlyArray<number>,
) {
  const fs = yield* FileSystem.FileSystem
  const registered = yield* fs
    .readFileString(file)
    .pipe(Effect.flatMap(Schema.decodeUnknownEffect(Schema.fromJsonString(Service.Info))), Effect.option)
  const fallback = fallbacks.find(
    (candidate) => Option.isSome(registered) && Number(new URL(registered.value.url).port) === candidate,
  )
  return yield* Service.incumbent({ file, url: serviceURL(hostname, fallback ?? port) })
})

function serviceURL(hostname: string, port: number) {
  return `http://${hostname.includes(":") ? `[${hostname}]` : hostname}:${port}`
}

function truthy(value?: string) {
  return value === "1" || value?.toLowerCase() === "true"
}

function addressInUse(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false
  if ("code" in error && error.code === "EADDRINUSE") return true
  return "cause" in error && addressInUse(error.cause)
}

function waitForStdinClose() {
  return Effect.callback<void>((resume) => {
    const close = () => resume(Effect.void)
    process.stdin.once("end", close)
    process.stdin.once("close", close)
    process.stdin.resume()
    if (process.stdin.readableEnded || process.stdin.destroyed) close()
    return Effect.sync(() => {
      process.stdin.off("end", close)
      process.stdin.off("close", close)
      process.stdin.pause()
    })
  })
}
