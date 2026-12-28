import { Service, type Endpoint, type EnsureOptions } from "@yukioshi/client/effect/service"
import { ClientError, isUnauthorizedError, YukiOshi } from "@yukioshi/client/promise"
import { YUKIOSHI_VERSION } from "../version"
import { Effect, Option, Redacted } from "effect"
import { Server, Standalone } from "../commands/commands"
import { Env } from "../env"
import { ServiceConfig } from "./service-config"
import { start } from "./standalone"
import { errorMessage } from "../util/error"
import { pureMode } from "@yukioshi/util/pure"

export type Args = {
  readonly server?: string
  readonly standalone?: boolean
  readonly mismatch?: "replace" | "ignore" | "error"
  /** Start the background service when none is running. When false, use a standalone server instead. */
  readonly autostart?: boolean
  readonly onStart?: EnsureOptions["onStart"]
  /** Port of the private server (`run --port`); 0 or unset picks a free one. */
  readonly port?: number
}

export type Resolved = {
  readonly endpoint: Endpoint
  readonly service?: ReturnType<typeof managedService>
  /** A private server started for this command alone. */
  readonly standalone?: boolean
}

export const resolve = Effect.fn("cli.server-connection.resolve")(function* (args: Args = {}) {
  const serverFlag = yield* Effect.serviceOption(Server).pipe(Effect.map(Option.flatten))
  const standaloneFlag = yield* Effect.serviceOption(Standalone)
  const server = args.server ?? Option.getOrUndefined(serverFlag)
  const standalone = args.standalone ?? Option.getOrElse(standaloneFlag, () => false)
  if (server !== undefined && standalone)
    return yield* Effect.fail(new Error("--server and --standalone cannot be combined"))
  // A running server has already loaded its plugins, so --pure never attaches to one.
  const pure = pureMode()
  if (server !== undefined && pure)
    return yield* Effect.fail(
      new Error("--pure cannot be used with a running server (--server, attach): that server has its own plugins"),
    )
  if (server !== undefined) {
    const password = yield* Env.password
    const username = yield* Env.username
    const endpoint = {
      url: server,
      auth: password ? { type: "basic" as const, username: username ?? "yukioshi", password: Redacted.value(password) } : undefined,
    } satisfies Endpoint
    const client = YukiOshi.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const health = yield* Effect.tryPromise({
      try: () => client.server.info({ signal: AbortSignal.timeout(5_000) }),
      catch: (cause) => connectError(endpoint, cause),
    })
    if (health.version !== YUKIOSHI_VERSION)
      process.stderr.write(
        `Warning: Server at ${endpoint.url} has version ${health.version}; this client is ${YUKIOSHI_VERSION}. Continuing anyway.\n`,
      )
    return { endpoint } satisfies Resolved
  }
  if (standalone || pure || (yield* ServiceConfig.read()).disabled === true) {
    return { endpoint: yield* start({ port: args.port }), standalone: true } satisfies Resolved
  }

  const mismatch = args.mismatch ?? "ignore"
  const options = yield* ServiceConfig.options({ checkVersion: mismatch !== "ignore" })
  if (args.autostart === false) {
    const endpoint = yield* Service.discover({ ...options, version: undefined })
    if (!endpoint) return { endpoint: yield* start({ port: args.port }), standalone: true } satisfies Resolved
    return { endpoint, service: managedService(options) } satisfies Resolved
  }
  return {
    endpoint: yield* resolveManaged({ ...options, onStart: args.onStart }, mismatch),
    service: managedService(options),
  } satisfies Resolved
})

/** For commands that only work with the background service, which other clients share and which has plugins loaded. */
export const rejectPure = Effect.suspend(() =>
  pureMode()
    ? Effect.fail(new Error("--pure cannot be used with the background service; run the command without it"))
    : Effect.void,
)

function managedService(options: EnsureOptions) {
  const reconnectOptions = { ...options, version: undefined }
  return {
    reconnect: () => Service.ensure(reconnectOptions),
    restart: () =>
      Effect.gen(function* () {
        yield* Service.stop({ file: options.file, pty: "handoff" })
        yield* Service.ensure(reconnectOptions)
      }),
  }
}

export const shutdownPersistentPty = Effect.fn("cli.server-connection.shutdown-persistent-pty")(function* (
  options: EnsureOptions,
) {
  const endpoint = yield* Service.discover({ ...options, version: undefined })
  if (!endpoint) return
  const client = YukiOshi.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
  yield* Effect.tryPromise(() => client.experimental.persistentPty.shutdown())
})

const resolveManaged = Effect.fnUntraced(function* (options: EnsureOptions, mismatch: NonNullable<Args["mismatch"]>) {
  if (mismatch === "replace") return yield* Service.ensure(options)
  if (mismatch === "ignore") return yield* Service.ensure({ ...options, version: undefined })

  const compatible = yield* Service.discover(options)
  if (compatible !== undefined) return compatible
  const existing = yield* Service.discover({ ...options, version: undefined })
  if (existing !== undefined)
    return yield* Effect.fail(new Error("Background server version does not match this client"))
  return yield* Service.ensure(options)
})

function connectError(endpoint: Endpoint, cause: unknown) {
  if (isUnauthorizedError(cause)) {
    return new Error(
      endpoint.auth === undefined
        ? `Server at ${endpoint.url} requires a password; set YUKIOSHI_SERVER_PASSWORD`
        : `Server at ${endpoint.url} rejected the password`,
      { cause },
    )
  }
  if (cause instanceof ClientError && cause.reason === "Transport")
    return new Error(
      `Could not reach server at ${endpoint.url}: ${errorMessage(cause.cause ?? cause)}\nStart one with \`yukioshi serve\` (it prints its address), check that the URL and port are right, and check any firewall or VPN in between.`,
      { cause },
    )
  return new Error(
    `Server at ${endpoint.url} did not provide a compatible V2 health response: ${errorMessage(cause)}`,
    { cause },
  )
}

export * as ServerConnection from "./server-connection"
