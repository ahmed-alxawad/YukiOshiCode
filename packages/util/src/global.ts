import path from "path"
import fs from "fs"
import os from "os"
import { Context, Effect, Layer } from "effect"
// XDG on runtimes with a home directory; one tmp-rooted directory on workerd.
// The variants resolve through the `workerd` bundle condition, like the
// native-module stubs, so no runtime sniffing happens here.
import { roots } from "#global-roots"
import { Flock } from "./flock.js"
import { makeGlobalNode } from "./effect/app-node.js"

const app = "yukioshi"
const { data, cache, config, state, tmp } = roots(app)

const paths = {
  get home() {
    return process.env.YUKIOSHI_TEST_HOME ?? os.homedir()
  },
  data,
  bin: path.join(cache, "bin"),
  log: path.join(data, "log"),
  repos: path.join(data, "repos"),
  cache,
  config,
  state,
  tmp,
}

export const Path = paths

/** The config folder in force: YUKIOSHI_CONFIG_DIR when set, else the XDG one. */
export const configDir = () => process.env.YUKIOSHI_CONFIG_DIR ?? Path.config

/**
 * The folders that hold the local server's sign-in (service.json is written in the state folder, its password in the
 * config folder). The agent backend hides them from every agent, so both are resolved here and cannot drift apart.
 */
// An empty YUKIOSHI_CONFIG_DIR is no folder: path.resolve("") would name the working directory and hide it from agents.
export const serverFolders = () =>
  [...new Set([configDir() || Path.config, Path.config, Path.state].map((dir) => path.resolve(dir)))]

Flock.setGlobal({ state })

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Global") {}

export interface Interface {
  readonly home: string
  readonly data: string
  readonly cache: string
  readonly config: string
  readonly state: string
  readonly tmp: string
  readonly bin: string
  readonly log: string
  readonly repos: string
}

export function make(input: Partial<Interface> = {}): Interface {
  // The acquired service canonicalizes default tmp; use it instead of Path.tmp for path comparisons.
  return {
    home: Path.home,
    data: Path.data,
    cache: Path.cache,
    config: Path.config,
    state: Path.state,
    tmp: input.tmp ?? Path.tmp,
    bin: Path.bin,
    log: Path.log,
    repos: Path.repos,
    ...input,
  }
}

const OWNER_ONLY = 0o700

// Sessions, credentials and audit logs live in these folders. A folder that already exists keeps its old mode,
// so tighten it here too. Windows relies on the profile folder's ACLs instead.
const restrictToOwner = (directories: ReadonlyArray<string>) =>
  Effect.forEach(
    directories,
    (directory) =>
      Effect.promise(() =>
        process.platform === "win32"
          ? Promise.resolve()
          : fs.promises.chmod(directory, OWNER_ONLY).catch((error: unknown) =>
              console.warn(
                `yukioshi: could not restrict ${directory} to owner-only: ${error instanceof Error ? error.message : error}`,
              ),
            ),
      ),
    { discard: true },
  )

const acquire = (input: Partial<Interface>) =>
  Effect.gen(function* () {
    const service = Service.of(make(input))
    yield* Effect.promise(() =>
      Promise.all(
        [service.data, service.config, service.state, service.log, service.bin, service.repos, service.tmp].map(
          (directory) => fs.promises.mkdir(directory, { recursive: true, mode: OWNER_ONLY }),
        ),
      ),
    )
    yield* restrictToOwner([service.data, service.config, service.state, service.log])
    const canonicalTmp = yield* Effect.promise(() => fs.promises.realpath(service.tmp))
    return Service.of({ ...service, tmp: input.tmp ?? canonicalTmp })
  })

const layer = Layer.effect(
  Service,
  Effect.suspend(() => acquire({ config: configDir() })),
)

export const node = makeGlobalNode({ service: Service, layer: layer, deps: [] })

export const layerWith = (input: Partial<Interface>) => Layer.effect(Service, acquire(input))

export * as Global from "./global.js"
