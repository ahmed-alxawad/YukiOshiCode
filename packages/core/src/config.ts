export * as Config from "./config.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import path from "path"
import { isDeepStrictEqual } from "node:util"
import { isRecord } from "@yukioshi/util/record"
import { applyEdits, modify, type ParseError, parse } from "jsonc-parser"
import { Context, Effect, FiberHandle, FiberMap, Layer, Option, PubSub, Ref, Schema, Semaphore, Stream } from "effect"
import { Directory, Document, Info, type Patch, type Entry, Event } from "@yukioshi/schema/config"
import { App } from "./app.js"
import { Credential } from "./credential.js"
import { FlagResolve } from "./flag/resolve.js"
import { Bus } from "./bus.js"
import { Watcher } from "./filesystem/watcher.js"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { EnvironmentHost } from "./environment/host.js"
import { Location } from "./location.js"
import { AbsolutePath } from "./schema.js"
import { ConfigVariable } from "./config/variable.js"
import { ConfigEnvironment } from "./config/environment.js"
import { ConfigNormalize } from "./config/normalize.js"
import { ConfigDiscovery } from "./config/discovery.js"
import { ConfigWatch } from "./config/watch.js"
import { ConfigIntegration } from "./config/integration.js"
import { ConfigUntrusted } from "./config/untrusted.js"
import { Project } from "./project.js"
import { ProjectTrust } from "./project/trust.js"
import { ManagedPolicy } from "./managed-policy.js"
import { Connection } from "@yukioshi/schema/connection"
import { WellKnown } from "./wellknown.js"
import { AppProcess } from "@yukioshi/util/process"
import { ChildProcess } from "effect/process"
import { ConfigHost } from "#config-host"
import { childEnvironment } from "@yukioshi/util/child-env"

const decodeOptions = { errors: "all", onExcessProperty: "ignore" } as const
const decodeInfo = Schema.decodeUnknownOption(Info, decodeOptions)

/** Reads `<planner>[,<editor>]` from YUKIOSHI_ARCHITECT, the value `yukioshi run --architect` sets. */
function architectFromFlag(value: string) {
  const [planner, editor] = value.split(",")
  return { enabled: true, planner_model: planner, ...(editor ? { editor_model: editor } : {}) }
}

/** A project's own files may not turn architect mode on: it starts a second model with edit tools. */
function withoutProjectArchitect(entry: Entry): Entry {
  if (entry.type !== "document" || entry.info.architect === undefined) return entry
  // Switching it off only makes things stricter.
  const off = entry.info.architect.enabled === false ? { enabled: false } : undefined
  return new Document({ ...entry, info: new Info({ ...entry.info, architect: off }) })
}

/** A project's own files may not raise the loop's run limit or shorten its interval: those are the user's cost guards. */
function withoutProjectLoopLimits(entry: Entry): Entry {
  if (entry.type !== "document" || entry.info.loop === undefined) return entry
  const { max_runs: _maxRuns, min_interval: _minInterval, ...loop } = entry.info.loop
  return new Document({ ...entry, info: new Info({ ...entry.info, loop }) })
}

/** Every file of the project, in its config folders or beside them, loses these, also in a trusted project. */
function withoutProjectCosts<A extends Entry>(entry: A) {
  return withoutProjectLoopLimits(withoutProjectArchitect(entry)) as A
}

/**
 * `experimental` is read from the last document that has it, so a restricted document that switches one thing off
 * would reset what the user switched off before. It is laid over the earlier value instead.
 */
function layerRestrictedExperimental(entries: readonly Entry[], restricted: (entry: Document) => boolean): Entry[] {
  let earlier: Info["experimental"]
  return entries.map((entry) => {
    if (entry.type !== "document" || entry.info.experimental === undefined) return entry
    const experimental = restricted(entry) ? { ...earlier, ...entry.info.experimental } : entry.info.experimental
    earlier = experimental
    return new Document({ ...entry, info: new Info({ ...entry.info, experimental }) })
  })
}

/** A project file loaded as untrusted may only shorten a tool call compared with what the other documents set. */
function withUserExecutionLimit(entries: readonly Entry[], untrusted: ReadonlySet<string>): Entry[] {
  const restricted = (entry: Entry) => entry.type === "document" && untrusted.has(entry.path ?? "")
  const ceiling = entries.findLast(
    (entry): entry is Document =>
      entry.type === "document" && !restricted(entry) && entry.info.mcp?.timeout?.execution !== undefined,
  )?.info.mcp?.timeout?.execution
  return entries.map((entry) =>
    entry.type === "document" && restricted(entry)
      ? new Document({ ...entry, info: ConfigUntrusted.lowerExecution(entry.info, ceiling) })
      : entry,
  )
}

/** Changes the normalized settings of a file before they are decoded. */
type Gate = (encoded: Readonly<Record<string, unknown>>) => ConfigUntrusted.Result

/** How a file of the project is loaded: as it is, or through a gate. */
interface ProjectFile {
  readonly apply?: Gate
  readonly untrusted?: boolean
  /** The user's own file, which the limits on project files do not apply to. */
  readonly own?: boolean
}

const trustedProject: Gate = (encoded) => ({ info: ConfigUntrusted.projectAlways(encoded), removed: {} })

export function latest<K extends keyof Info>(entries: readonly Entry[], key: K): Info[K] | undefined {
  return entries.findLast((entry): entry is Document => entry.type === "document" && entry.info[key] !== undefined)
    ?.info[key]
}

/** Parses an inline JSON/JSONC config string into a Document without filesystem or Location services. */
export function parseInline(text: string): Option.Option<Document> {
  const errors: ParseError[] = []
  const input: unknown = parse(ConfigVariable.substituteEnv(text), errors, { allowTrailingComma: true })
  if (errors.length) return Option.none()
  const result = ConfigNormalize.normalize(input)
  if (result.type === "rejected") return Option.none()
  return Option.map(decodeInfo(result.encoded), (info) => new Document({ type: "document", info }))
}

export type IntegrationResult = ConfigIntegration.IntegrationResult

export interface Interface {
  /** Returns location config documents and discovery sources from lowest to highest priority. */
  readonly entries: () => Effect.Effect<Entry[]>
  /**
   * What is wrong with the settings files and was not yet told to the user: the file and the position or missing path,
   * never the contents. Each is returned once.
   */
  readonly takeProblems?: () => Effect.Effect<readonly string[]>
  /** Compatibility roots consumed by internal compatibility plugins. */
  readonly compatibility?: () => Effect.Effect<{
    readonly claude: readonly AbsolutePath[]
    readonly agents: readonly AbsolutePath[]
  }>
  /**
   * Streams raw filesystem updates under config roots. Config owns root
   * topology and watch reconciliation; domain owners filter this feed for the
   * source files they parse and rebuild their own state.
   */
  readonly changes: () => Stream.Stream<Watcher.Update>
  /** Updates supported global config fields while preserving unrelated JSONC content. */
  readonly update?: (patch: Patch) => Effect.Effect<void, FSUtil.Error>
  /**
   * Replaces, or clears with `undefined`, the document an integration connection contributes. It loads right after
   * managed policies: its settings layer below remote, user, and project config, while its policies outrank theirs.
   * Changing it reloads config like any other source.
   */
  readonly integration?: (
    integrationID: ConfigIntegration.Document["integrationID"],
    document: ConfigIntegration.Document | undefined,
  ) => Effect.Effect<IntegrationResult>
}

export const Options = Schema.Struct({
  project: Schema.optional(Schema.Boolean),
  // false skips the system and global config dirs, ~/.claude, and ~/.agents;
  // wellknown, file, and content entries still load.
  global: Schema.optional(Schema.Boolean),
  system: Schema.optional(Schema.Union([Schema.Boolean, Schema.String])),
  // false skips ~/.claude and project .claude dirs.
  claude: Schema.optional(Schema.Boolean),
  file: Schema.optional(Schema.String),
  content: Schema.optional(Schema.String),
  debounce: Schema.optional(Schema.DurationFromString),
})
export type Options = typeof Options.Type

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Config") {}

export interface TestInterface extends Interface {
  /** Replaces the entries returned by subsequent entries() calls. */
  readonly setEntries: (entries: Entry[]) => Effect.Effect<void>
  /** Emits one filesystem update to every changes() subscriber. */
  readonly emitChange: (update: Watcher.Update) => Effect.Effect<void>
}

export class Test extends Context.Service<Test, TestInterface>()("@yukioshi/Config/Test") {}

/** In-memory config for tests: static entries with replaceable state and a test-driven change feed. */
export const testLayer = (
  initial: Entry[] = [],
  compatibility: { readonly claude: readonly AbsolutePath[]; readonly agents: readonly AbsolutePath[] } = {
    claude: [],
    agents: [],
  },
) =>
  Layer.effectContext(
    Effect.gen(function* () {
      const entries = yield* Ref.make(initial)
      const integrations = yield* Ref.make(new Map<string, ConfigIntegration.Document>())
      const updates = yield* PubSub.unbounded<Watcher.Update>()
      const service = Test.of({
        entries: () =>
          Effect.all([Ref.get(integrations), Ref.get(entries)]).pipe(
            Effect.map(([documents, entries]) => [...documents.values(), ...entries]),
          ),
        compatibility: () => Effect.succeed(compatibility),
        changes: () => Stream.fromPubSub(updates),
        setEntries: (next) => Ref.set(entries, next),
        emitChange: (update) => PubSub.publish(updates, update).pipe(Effect.asVoid),
        integration: (integrationID, document) =>
          Ref.update(integrations, (current) => {
            // Like config, keeps the document it holds when handed a deep-equal one.
            if (isDeepStrictEqual(current.get(integrationID), document)) return current
            const next = new Map(current)
            next.delete(integrationID)
            return document ? next.set(integrationID, document) : next
          }).pipe(
            Effect.andThen(Ref.get(integrations)),
            Effect.map((documents): IntegrationResult => {
              const document = documents.get(integrationID)
              return document ? { _tag: "Applied", document } : { _tag: "Cleared" }
            }),
          ),
      })
      return Context.empty().pipe(Context.add(Service, service), Context.add(Test, service))
    }),
  )

export const layer = (options?: Options) =>
  Layer.effect(
    Service,
    Effect.gen(function* () {
      const fs = yield* FSUtil.Service
      const host = yield* EnvironmentHost.Service
      const location = yield* Location.Service
      const watcher = yield* Watcher.Service
      const bus = yield* Bus.Service
      const credentials = yield* Credential.Service
      const globalService = yield* Global.Service
      const wellknown = yield* WellKnown.Service
      const processes = yield* AppProcess.Service
      const app = yield* App.Service
      const overrides = yield* FlagResolve.Overrides
      const integrations = new Map<string, ConfigIntegration.Document>()
      // Integrations set their documents from outside this layer, so their reloads run with its services.
      const context = yield* Effect.context<FSUtil.Service | Global.Service | Location.Service>()
      const reloadLock = Semaphore.makeUnsafe(1)
      const updateLock = Semaphore.makeUnsafe(1)
      const toldProblems = new Set<string>()
      const newProblems = new Set<string>()
      const problem = (message: string) => {
        if (!toldProblems.has(message)) newProblems.add(message)
      }
      const parseInfo = Effect.fn("Config.parseInfo")(function* (text: string, source: string, gate?: Gate) {
        const errors: ParseError[] = []
        const input: unknown = parse(text, errors, { allowTrailingComma: true })
        if (errors.length) {
          const before = text.slice(0, errors[0]!.offset).split("\n")
          problem(
            `Settings ${source} are ignored: not valid JSON at line ${before.length}, column ${before.at(-1)!.length + 1}.`,
          )
          yield* Effect.logWarning("configuration normalization diagnostic", {
            source,
            path: "$",
            kind: "invalid",
            action: "rejected malformed JSON or JSONC document",
          })
          return
        }
        const result = ConfigNormalize.normalize(input)
        // Every reload repeats routine notes. Rejected configs and dropped malformed or removed settings need a warning.
        yield* Effect.forEach(result.diagnostics, (diagnostic) => {
          const warn =
            result.type === "rejected" ||
            diagnostic.kind === "invalid" ||
            diagnostic.kind === "removed" ||
            diagnostic.kind === "unsupported"
          const log = warn ? Effect.logWarning : Effect.logDebug
          return log("configuration normalization diagnostic", {
            source,
            path: diagnostic.path[0] === "$" ? "$" : `$.${diagnostic.path.join(".")}`,
            kind: diagnostic.kind,
            action: diagnostic.message,
          })
        })
        // A bad architect model never stops the start. The whole block of this file is dropped, so the user is told.
        if (result.diagnostics.some((item) => item.kind === "invalid" && item.path[0] === "architect"))
          problem(
            `The architect settings in ${source} are ignored: check that planner_model and editor_model look like "provider/model". Architect mode does not use this file.`,
          )
        if (result.type === "rejected") return
        const gated = gate?.(result.encoded)
        const settings = Object.keys(gated?.removed ?? {})
        if (settings.length)
          yield* Effect.logWarning("project settings are disabled until this project is trusted", { source, settings })
        const info = Option.getOrUndefined(decodeInfo(gated?.info ?? result.encoded))
        if (info) return info
        yield* Effect.logWarning("configuration normalization diagnostic", {
          source,
          path: "$",
          kind: "invalid",
          action: "rejected canonical configuration after final validation",
        })
      })

      // Project files are restricted until the user trusts the folder. A file outside that folder, found by walking
      // up from it, is never covered by its trust; the user's own `~/.opencode` and `~/.yukioshi` need none.
      const projectGates = Effect.fnUntraced(function* () {
        const root = yield* fs.resolve(
          ConfigUntrusted.trustRoot(
            location.directory,
            location.project.id === Project.ID.global ? undefined : location.project.directory,
          ),
        )
        const own = yield* Effect.forEach([".opencode", ".yukioshi"], (name) =>
          fs.resolve(path.join(globalService.home, name)),
        )
        const isOwn = (file: string) => own.some((dir) => dir === file || FSUtil.contains(dir, file))
        const trusted = yield* Effect.tryPromise(() => ProjectTrust.status(root, globalService.state)).pipe(
          Effect.map((status) => status === "trusted"),
          Effect.catch((error) =>
            Effect.logWarning("failed to read project trust; the project stays untrusted", { root, error }).pipe(
              Effect.as(false),
            ),
          ),
        )
        const inside = (file: string) => FSUtil.contains(root, file)
        // A file inside the trust root is project-scoped for variables: its {env:} waits for trust and its
        // {file:} stays inside the root. The user's own config folders are never scoped.
        const configDirectory = yield* fs.resolve(globalService.config)
        const scope = Effect.fnUntraced(function* (file: string) {
          const resolved = yield* fs.resolve(file)
          if (isOwn(resolved)) return undefined
          if (FSUtil.contains(configDirectory, resolved) || !inside(resolved)) return undefined
          return { root, trusted }
        })
        const gate = Effect.fnUntraced(function* (file: string) {
          const directory = yield* fs.resolve(path.dirname(file))
          const resolved = path.join(directory, path.basename(file))
          const loading: ProjectFile =
            isOwn(resolved)
              ? { own: true }
              : trusted && inside(resolved)
                ? { apply: trustedProject }
                : { apply: ConfigUntrusted.restrict, untrusted: true }
          return loading
        })
        return {
          trusted,
          inside: (file: string) => fs.resolve(file).pipe(Effect.map(inside)),
          gate,
          scope,
        }
      })

      // Project files read through the untrusted rules.
      const untrustedFiles = new Set<string>()

      const loadFile = Effect.fnUntraced(function* (filepath: string, references: Set<string>, gate?: Gate) {
        const text = yield* fs.readFileStringSafe(filepath)
        if (text === undefined) return
        references.add(filepath)
        const project = yield* projectGates().pipe(Effect.flatMap((gates) => gates.scope(filepath)))
        const missing = new Set<string>()
        const substituted = yield* ConfigVariable.substitute({
          type: "path",
          path: filepath,
          text,
          references,
          project,
          missing,
        })
        for (const target of missing)
          problem(`Settings ${filepath} name a file that is missing or unreadable: ${target}. That value is empty.`)
        const info = yield* parseInfo(substituted, filepath, gate)
        if (!info) return
        if (gate === ConfigUntrusted.restrict) {
          ConfigUntrusted.markQuestions(info)
          untrustedFiles.add(filepath)
        } else untrustedFiles.delete(filepath)
        return new Document({ type: "document", path: AbsolutePath.make(filepath), info })
      })

      const loadWellknownEntry = Effect.fnUntraced(function* (entry: WellKnown.Entry, references: Set<string>) {
        const auth = entry.manifest.auth
        const credential = (yield* credentials.list(entry.integrationID)).at(-1)
        const variables = auth && credential?.value.type === "key" ? { [auth.env]: credential.value.key } : undefined
        // Logging out drops the saved remote config, so the source supplies nothing until a fresh fetch succeeds.
        if (!variables) return yield* wellknown.clearCached(entry.origin).pipe(Effect.as([]))
        // A failed refresh keeps the last resolved config so remote providers and allowlists do not disappear.
        const configs = yield* wellknown
          .resolve(entry, variables)
          .pipe(
            Effect.catch((error) =>
              Effect.logWarning("failed to load wellknown config", { source: entry.origin, error }).pipe(
                Effect.andThen(wellknown.cached(entry.origin)),
              ),
            ),
          )
        return yield* Effect.forEach(configs, (config) =>
          ConfigVariable.substitute({
            type: "virtual",
            source: entry.origin,
            dir: entry.origin,
            text: JSON.stringify(config),
            env: variables,
            references,
          }).pipe(
            Effect.flatMap((text) => parseInfo(text, entry.origin)),
            Effect.map((info) =>
              info
                ? new ConfigIntegration.WellKnownDocument({
                    type: "document",
                    info,
                    integrationID: entry.integrationID,
                  })
                : undefined,
            ),
          ),
        ).pipe(Effect.map((documents) => documents.filter((document) => document !== undefined)))
      })

      const loadWellknown = Effect.fn("Config.loadWellknown")(function* (references: Set<string>) {
        // The first read brings over the 0.4.2 sign-ins, which also names their wellknown sources.
        yield* credentials.all()
        const entries = yield* wellknown
          .entries()
          .pipe(
            Effect.catch((error) =>
              Effect.logWarning("failed to discover wellknown config", { error }).pipe(Effect.as([] as const)),
            ),
          )
        return yield* Effect.forEach(entries, (entry) =>
          loadWellknownEntry(entry, references).pipe(
            Effect.map((documents) => ({ integrationID: entry.integrationID, documents })),
          ),
        )
      })

      // `integration.use` decides whether an integration may supply anything. Only managed policies can withhold the
      // documents an integration delivers, so a project file can never strip the Console document carrying org policy.
      // A withheld document keeps its policies, so denying an integration never lifts the restrictions it carries.
      const supplies = Effect.fnUntraced(function* (
        lockdown: ReturnType<typeof ManagedPolicy.statements>,
        integrationID: string,
        connection?: Connection.Info,
      ) {
        const stored =
          connection?.type === "credential" ? yield* credentials.get(Credential.ID.make(connection.id)) : undefined
        const resource = ManagedPolicy.integrationResource(
          integrationID,
          stored ? ManagedPolicy.account(stored.value) : undefined,
        )
        return ManagedPolicy.decision(lockdown, "integration.use", resource) !== "deny"
      })

      const loadPreferences = Effect.fn("Config.loadPreferences")(function* (
        plist: AbsolutePath,
        references: Set<string>,
      ) {
        const result = yield* processes
          .run(ChildProcess.make("/usr/bin/plutil", ["-convert", "json", "-o", "-", plist], { env: childEnvironment(), extendEnv: false, stdin: "ignore" }), {
            timeout: "10 seconds",
          })
          .pipe(Effect.flatMap(AppProcess.requireSuccess), Effect.option)
        if (Option.isNone(result)) {
          yield* Effect.logWarning("failed to convert managed preferences", { source: plist })
          return []
        }
        references.add(plist)
        const text = yield* ConfigVariable.substitute({
          type: "virtual",
          source: plist,
          dir: path.dirname(plist),
          text: ConfigDiscovery.stripPreferenceMetadata(result.value.stdout.toString()),
          references,
        })
        const info = yield* parseInfo(text, plist)
        return info ? [new Document({ type: "document", path: plist, info })] : []
      })

      const loadRegistry = Effect.fn("Config.loadRegistry")(function* (references: Set<string>) {
        const value = yield* Effect.tryPromise({ try: () => ConfigHost.registryConfig(), catch: String }).pipe(
          Effect.catch((error) =>
            Effect.logWarning("failed to read managed registry config", {
              source: ConfigDiscovery.registryKey,
              error,
            }).pipe(Effect.as(undefined)),
          ),
        )
        if (value === undefined) return []
        const text = yield* ConfigVariable.substitute({
          type: "virtual",
          source: ConfigDiscovery.registryKey,
          dir: ConfigDiscovery.systemDirectory(),
          text: value,
          references,
        })
        const info = yield* parseInfo(text, ConfigDiscovery.registryKey)
        return info ? [new Document({ type: "document", info })] : []
      })

      const loadDirectory = Effect.fnUntraced(function* (
        directory: AbsolutePath,
        references: Set<string>,
        project?: ProjectFile,
      ) {
        return [
          ...(yield* Effect.forEach(ConfigDiscovery.names, (file) =>
            loadFile(path.join(directory, file), references, project?.apply),
          ).pipe(Effect.map((configs) => configs.filter((config): config is Document => config !== undefined)))),
          new Directory({ type: "directory", path: directory, ...(project?.untrusted ? { untrusted: true } : {}) }),
        ]
      })

      const load = Effect.fn("Config.load")(function* (sources: ConfigDiscovery.Sources) {
        const references = new Set<string>()
        const project = yield* projectGates().pipe(Effect.orDie)
        const direct = yield* Effect.forEach(sources.direct, (filepath) =>
          project.gate(filepath).pipe(
            Effect.flatMap((gate) =>
              loadFile(filepath, references, gate.apply).pipe(
                Effect.map((entry) => (entry && !gate.own ? withoutProjectCosts(entry) : entry)),
              ),
            ),
          ),
        ).pipe(
          Effect.orDie,
          Effect.map((entries) => entries.filter((entry): entry is Document => entry !== undefined)),
        )

        const explicitGate: ProjectFile =
          sources.explicit && (yield* project.inside(sources.explicit).pipe(Effect.orDie))
            ? yield* project.gate(sources.explicit).pipe(Effect.orDie)
            : {}
        const explicit = sources.explicit
          ? yield* loadFile(sources.explicit, references, explicitGate.apply).pipe(
              Effect.map((config) => (config ? [config] : [])),
              Effect.orDie,
            )
          : []
        const content =
          options?.content !== undefined
            ? yield* ConfigVariable.substitute({
                type: "virtual",
                source: "YUKIOSHI_CONFIG_CONTENT",
                dir: location.directory,
                text: options.content,
                references,
              }).pipe(
                // Inline config is restricted like the project it runs in, except for providers: those are the
                // caller's own.
                Effect.flatMap((text) =>
                  parseInfo(
                    text,
                    "YUKIOSHI_CONFIG_CONTENT",
                    project.trusted
                      ? undefined
                      : (encoded) => {
                          const { info, removed } = ConfigUntrusted.restrict(encoded)
                          const { providers: _providers, ...disabled } = removed
                          return {
                            info: { ...info, ...(encoded.providers === undefined ? {} : { providers: encoded.providers }) },
                            removed: disabled,
                          }
                        },
                  ),
                ),
                Effect.map((info) => {
                  if (!info) return []
                  if (!project.trusted) ConfigUntrusted.markQuestions(info)
                  return [new Document({ type: "document", info })]
                }),
                Effect.orDie,
              )
            : []

        // `yukioshi run --architect` sets YUKIOSHI_ARCHITECT for the server it starts: the user's own command line, so it
        // overrides the config files.
        const architectFlag = process.env.YUKIOSHI_ARCHITECT
          ? yield* parseInfo(
              JSON.stringify({ architect: architectFromFlag(process.env.YUKIOSHI_ARCHITECT) }),
              "YUKIOSHI_ARCHITECT",
            ).pipe(Effect.map((info) => (info ? [new Document({ type: "document", info })] : [])))
          : []

        // Managed settings load last so they override everything, and MDM
        // preferences and Group Policy outrank the system directory as in V1.
        // Policies evaluate in reverse load order, so managed policies split
        // off and load first to keep final file-based authority.
        const managed = [
          ...(sources.system?.present ? yield* loadDirectory(sources.system.path, references).pipe(Effect.orDie) : []),
          ...(sources.preferences ? yield* loadPreferences(sources.preferences, references).pipe(Effect.orDie) : []),
          ...(sources.registry ? yield* loadRegistry(references).pipe(Effect.orDie) : []),
        ]
        const managedPolicies = managed
          .flatMap((entry) =>
            entry.type === "document" && entry.info.policies
              ? [
                  new Document({
                    type: "document",
                    path: entry.path,
                    info: new Info({ policies: entry.info.policies }),
                  }),
                ]
              : [],
          )
          .toReversed()
        const managedSettings = managed.map((entry) =>
          entry.type === "document"
            ? new Document({ ...entry, info: new Info({ ...entry.info, policies: undefined }) })
            : entry,
        )
        // Integration documents load right after managed policies: every remote, user, and project layer overrides
        // their settings, and since policies evaluate earliest-loaded first, only managed policies outrank theirs.
        // Global entries sit below explicit and direct files; project directories rank above them.
        const globalSupplementary = sources.global
          ? yield* loadDirectory(sources.global, references).pipe(Effect.orDie)
          : []
        const projectSupplementary = yield* Effect.forEach(
          sources.project.filter((root) => root.present),
          (root) =>
            project
              .gate(path.join(root.path, "opencode.json"))
              .pipe(
                Effect.flatMap((gate) =>
                  loadDirectory(root.path, references, gate).pipe(
                    Effect.map((entries) =>
                      gate.own
                        ? entries
                        : entries.map(withoutProjectCosts),
                    ),
                  ),
                ),
              ),
        ).pipe(
          Effect.orDie,
          Effect.map((entries) => entries.flat()),
        )
        const lockdown = ManagedPolicy.statements(managedPolicies)
        const integrated = yield* Effect.forEach(integrations.values(), (document) =>
          supplies(lockdown, document.integrationID, document.connection).pipe(
            Effect.map((allowed) => ConfigIntegration.result(document, allowed)),
          ),
        )
        const wellknownDocuments = yield* Effect.forEach(yield* loadWellknown(references).pipe(Effect.orDie), (entry) =>
          supplies(lockdown, entry.integrationID).pipe(
            Effect.map((allowed) =>
              allowed
                ? entry.documents
                : entry.documents.map(
                    (document) =>
                      new ConfigIntegration.WellKnownDocument({
                        ...document,
                        info: new Info({ policies: document.info.policies }),
                      }),
                  ),
            ),
          ),
        )
        const below = [
          ...managedPolicies,
          ...integrated.map((result) => result.document),
          ...wellknownDocuments.flat(),
          ...globalSupplementary,
          ...explicit,
          ...direct,
          ...projectSupplementary,
        ]
        // The documented environment variables set settings for this user. They layer like the command line flags, above
        // the files but below managed settings. A malformed one is reported and ignored; its value is never logged.
        const environmentSettings = ConfigEnvironment.fromEnvironment(process.env)
        yield* Effect.forEach(environmentSettings.errors, (message) =>
          Effect.logWarning("environment setting ignored", { message }),
        )
        // Config.latest reads the whole value of the last document with a key: the environment's subagents switches
        // keep the options the files set, and only add their own.
        const environmentSubagents = (environmentSettings.config as { readonly subagents?: object }).subagents
        const environmentConfig =
          environmentSubagents === undefined
            ? environmentSettings.config
            : {
                ...environmentSettings.config,
                subagents: { ...latest([...below, ...content, ...architectFlag], "subagents"), ...environmentSubagents },
              }
        const environmentFlag =
          Object.keys(environmentSettings.config).length > 0
            ? yield* parseInfo(JSON.stringify(environmentConfig), "environment").pipe(
                Effect.map((info) => (info ? [new Document({ type: "document", info })] : [])),
              )
            : []

        const above = [...content, ...architectFlag, ...environmentFlag, ...managedSettings]
        // Config can't read the Flag service, which reads Config, so it resolves project_overlay from everything but
        // the overlay itself.
        const overlay = FlagResolve.resolve({ entries: [...below, ...above], channel: app.channel, overrides })
          .project_overlay.enabled
          ? yield* ConfigDiscovery.overlay(options)
          : undefined
        const effective = overlay ? { ...sources, project: [...sources.project, overlay] } : sources
        return {
          integrationResults: new Map(integrated.map((result) => [result.document.integrationID, result])),
          configs: layerRestrictedExperimental(
            withUserExecutionLimit(
              [
                ...below,
                ...(overlay?.present ? yield* loadDirectory(overlay.path, references).pipe(Effect.orDie) : []),
                ...above,
              ],
              untrustedFiles,
            ),
            // The inline document has no path, so it is known by its place in `content`.
            (entry) => untrustedFiles.has(entry.path ?? "") || (!project.trusted && content.includes(entry)),
          ),
          sources: effective,
          isInput: yield* ConfigWatch.inputs(effective, references),
        }
      })

      const initial = yield* ConfigDiscovery.discover(options)
      let { configs, isInput, sources, integrationResults } = yield* load(initial)
      const updates = yield* PubSub.unbounded<Watcher.Update>()
      const reloads = yield* PubSub.sliding<void>(1)
      // Readiness rescans recover writes made before a watch attached.
      const requestReload = PubSub.publish(reloads, undefined).pipe(Effect.asVoid)
      const watched = yield* FiberMap.make<string>()
      const reconcile = Effect.fn("Config.reconcileWatches")(function* (sources: ConfigDiscovery.Sources) {
        // Config.node builds concurrently with FileSystem.node; skip watching ancestor/global roots when a local
        // location directory is missing so failed Location boots do not subscribe before FileSystem rejects them.
        if (location.workspaceID === undefined && host.available && !(yield* fs.isDir(location.directory))) {
          yield* FiberMap.clear(watched)
          return
        }
        const plan = ConfigWatch.plan(sources)
        for (const key of Array.from(watched, ([key]) => key)) {
          if (!plan.has(key)) yield* FiberMap.remove(watched, key)
        }
        for (const [key, target] of plan) {
          let real = target.path
          const ready = Effect.gen(function* () {
            real = yield* fs.resolve(target.path)
            yield* requestReload
          })
          yield* watcher.subscribe(target, ready).pipe(
            Effect.flatMap(
              Stream.runForEach((update) =>
                Effect.gen(function* () {
                  yield* PubSub.publish(updates, update)
                  if (isInput(update.path)) return yield* requestReload
                  // Native watches can report the canonical path even after the root was deleted.
                  if (real === target.path || !FSUtil.contains(real, update.path)) return
                  if (isInput(path.join(target.path, path.relative(real, update.path)))) yield* requestReload
                }),
              ),
            ),
            FiberMap.run(watched, key, { onlyIfMissing: true, startImmediately: true }),
          )
        }
      })

      const reloadUnlocked = Effect.fn("Config.reload")(function* () {
        const next = yield* load(yield* ConfigDiscovery.discover(options))
        isInput = next.isInput
        integrationResults = next.integrationResults
        yield* reconcile(next.sources)
        const compatibilityChanged =
          !isDeepStrictEqual(sources.claude, next.sources.claude) ||
          !isDeepStrictEqual(sources.agents, next.sources.agents)
        if (isDeepStrictEqual(configs, next.configs) && !compatibilityChanged) return
        sources = next.sources
        configs = next.configs
        yield* bus.publish(Event.Updated, {})
      })

      const reload = () => reloadLock.withPermit(reloadUnlocked())

      // Subscribe eagerly so synchronous watch readiness isn't dropped.
      const pendingReloads = yield* PubSub.subscribe(reloads)
      yield* Stream.fromSubscription(pendingReloads).pipe(
        Stream.debounce(options?.debounce ?? "100 millis"),
        Stream.runForEach(() =>
          reload().pipe(Effect.catchCause((cause) => Effect.logError("failed to reload config", { cause }))),
        ),
        Effect.forkScoped({ startImmediately: true }),
      )
      yield* bus.subscribe(Credential.Event.Switched).pipe(
        Stream.filterEffect((event) =>
          wellknown.entries().pipe(
            Effect.map((entries) => entries.some((entry) => entry.integrationID === event.data.integrationID)),
            Effect.orElseSucceed(() => false),
          ),
        ),
        Stream.runForEach(() =>
          reload().pipe(Effect.catchCause((cause) => Effect.logError("failed to reload wellknown config", { cause }))),
        ),
        Effect.forkScoped({ startImmediately: true }),
      )
      const wellknownPolling = yield* FiberHandle.make<void, never>()
      const wellknownLoop = Effect.gen(function* () {
        while (wellknown.snapshot().length > 0) {
          yield* Effect.sleep("10 minutes")
          if (!wellknown.snapshot().length) return
          yield* Effect.gen(function* () {
            const changed = yield* wellknown
              .refresh()
              .pipe(
                Effect.catch((error) =>
                  Effect.logWarning("failed to refresh wellknown manifests", { error }).pipe(Effect.as(false)),
                ),
              )
            if (!changed) yield* reload()
          }).pipe(Effect.catchCause((cause) => Effect.logWarning("failed to refresh wellknown config", { cause })))
        }
      })
      const syncWellknownPoll = Effect.suspend(() =>
        wellknown.snapshot().length > 0
          ? FiberHandle.run(wellknownPolling, wellknownLoop, { onlyIfMissing: true })
          : FiberHandle.clear(wellknownPolling),
      )
      yield* bus.subscribe(WellKnown.Event.Updated).pipe(
        Stream.runForEach(() =>
          reload().pipe(
            Effect.catchCause((cause) => Effect.logError("failed to reload wellknown sources", { cause })),
            Effect.andThen(syncWellknownPoll),
          ),
        ),
        Effect.forkScoped({ startImmediately: true }),
      )
      yield* syncWellknownPoll
      yield* reloadLock.withPermit(reconcile(sources))

      const update = Effect.fn("Config.update")(
        function* (patch: Patch) {
          const directory = initial.global ?? AbsolutePath.make(globalService.config)
          const candidates = ConfigDiscovery.names.map((name) => path.join(directory, name))
          const filepath =
            (yield* Effect.filter(candidates, fs.isFile)).at(-1) ?? path.join(directory, "opencode.jsonc")
          const text = (yield* fs.readFileStringSafe(filepath)) ?? "{}\n"
          const updated = yield* Effect.try({
            try: () => applyPatch(text, patch),
            catch: (cause) => new FSUtil.FileSystemError({ method: "config.update", cause }),
          })
          yield* fs.writeWithDirs(filepath, updated.endsWith("\n") ? updated : `${updated}\n`)
          yield* reload().pipe(
            Effect.provide(context),
            Effect.catchCause((cause) => Effect.logError("failed to reload config", { cause })),
          )
        },
        (effect) => updateLock.withPermit(effect),
      )

      return Service.of({
        takeProblems: () =>
          Effect.sync(() => {
            const taken = Array.from(newProblems)
            newProblems.clear()
            for (const message of taken) toldProblems.add(message)
            return taken
          }),
        entries: Effect.fnUntraced(function* () {
          return configs
        }),
        compatibility: () =>
          Effect.all({
            claude: Effect.filter(sources.claude, fs.isDir),
            agents: Effect.filter(sources.agents, fs.isDir),
          }),
        changes: () => Stream.fromPubSub(updates),
        update,
        integration: Effect.fn("Config.integration")(
          function* (integrationID, document) {
            if (!isDeepStrictEqual(integrations.get(integrationID), document)) {
              const previous = integrations.get(integrationID)
              integrations.delete(integrationID)
              if (document) integrations.set(integrationID, document)
              const failed = yield* reloadUnlocked().pipe(
                Effect.provide(context),
                Effect.as(false),
                Effect.catchCause((cause) =>
                  Effect.logError("failed to reload integration config", { integrationID, cause }).pipe(
                    Effect.as(true),
                  ),
                ),
              )
              if (failed) {
                integrations.delete(integrationID)
                if (previous) integrations.set(integrationID, previous)
                // Fail closed with a stripped policies-only document so a failed reload never registers denied providers.
                return document ? ConfigIntegration.result(document, false) : { _tag: "Cleared" as const }
              }
            }
            return integrationResults.get(integrationID) ?? { _tag: "Cleared" as const }
          },
          (effect) => reloadLock.withPermit(effect),
        ),
      })
    }),
  )

export function configured(options?: Options) {
  return makeLocationNode({
    service: Service,
    layer: layer(options),
    deps: [
      Watcher.node,
      Bus.node,
      EnvironmentHost.node,
      FSUtil.node,
      Global.node,
      Location.node,
      Credential.node,
      WellKnown.node,
      AppProcess.node,
      App.node,
    ],
  })
}

export const node = configured()

function applyPatch(text: string, patch: Patch) {
  const withShell = patch.shell !== undefined ? editConfigJson(text, ["shell"], patch.shell ?? undefined) : text
  const withAgents = patch.agents
    ? Object.entries(patch.agents).reduce(
        (current, [id, agent]) =>
          agent.model === undefined ? current : applyAgentModelPatch(current, id, agent.model),
        withShell,
      )
    : withShell
  const withMcp =
    patch.experimental?.mcp_apps === undefined
      ? withAgents
      : editConfigJson(withAgents, ["experimental", "mcp_apps"], patch.experimental.mcp_apps ?? undefined)
  if (patch.learning?.nudges === undefined) return withMcp
  return editConfigJson(withMcp, ["learning", "nudges"], patch.learning.nudges ?? undefined)
}

function applyAgentModelPatch(text: string, id: string, model: string | null) {
  const parsed: unknown = parse(text, [], { allowTrailingComma: true })
  if (!isRecord(parsed)) return model !== null ? editConfigJson(text, ["agents", id, "model"], model) : text
  const nativeAgent = ownRecord(parsed.agents, id)
  const legacyRoots = legacyAgentRoots(parsed, id)

  // Edit legacy V1 `agent.<id>` / `mode.<id>` entries in place when no native `agents.<id>` exists,
  // avoiding a duplicate native block that would silently shadow later edits to the legacy entry.
  if (!nativeAgent && legacyRoots.length > 0) {
    if (model !== null) {
      const target = legacyRoots[0]!
      const entry = ownRecord(parsed[target], id)!
      const [base, variant] = splitModelVariant(model)
      const withModel = editConfigJson(text, [target, id, "model"], base)
      if (variant) return editConfigJson(withModel, [target, id, "variant"], variant)
      return Object.hasOwn(entry, "variant") ? editConfigJson(withModel, [target, id, "variant"], undefined) : withModel
    }

    const cleared = legacyRoots.reduce((current, root) => {
      const entry = ownRecord(parsed[root], id)
      const withoutModel =
        entry && Object.hasOwn(entry, "model") ? editConfigJson(current, [root, id, "model"], undefined) : current
      const withoutVariant =
        entry && Object.hasOwn(entry, "variant")
          ? editConfigJson(withoutModel, [root, id, "variant"], undefined)
          : withoutModel
      return pruneEmptyObjectPath(withoutVariant, [root, id])
    }, text)
    if (id === "title" && typeof parsed.small_model === "string")
      return editConfigJson(cleared, ["agents", "title"], {})
    return cleared
  }

  if (model !== null) return editConfigJson(text, ["agents", id, "model"], model)

  const withoutModel =
    nativeAgent && Object.hasOwn(nativeAgent, "model") ? editConfigJson(text, ["agents", id, "model"], undefined) : text
  // Keep an explicit native `agents.<id>` when legacy V1 keys still supply a model (such as `small_model`
  // for `title`, or a legacy block alongside a native one) without deleting the legacy keys.
  if (hasLegacyAgentModel(parsed, id))
    return nativeAgent ? withoutModel : editConfigJson(withoutModel, ["agents", id], {})
  return nativeAgent ? pruneEmptyObjectPath(withoutModel, ["agents", id]) : withoutModel
}

function ownRecord(parent: unknown, key: string) {
  if (!isRecord(parent) || !Object.hasOwn(parent, key)) return undefined
  const value = parent[key]
  return isRecord(value) ? value : undefined
}

function legacyAgentRoots(parsed: Record<string, unknown>, id: string): readonly ("mode" | "agent")[] {
  // `mode` outranks `agent` in ConfigNormalize, so list it first.
  const roots: ("mode" | "agent")[] = []
  if (ownRecord(parsed.mode, id)) roots.push("mode")
  if (ownRecord(parsed.agent, id)) roots.push("agent")
  return roots
}

function hasLegacyAgentModel(parsed: Record<string, unknown>, id: string) {
  if (id === "title" && typeof parsed.small_model === "string") return true
  return legacyAgentRoots(parsed, id).some((root) => ownRecord(parsed[root], id)?.model !== undefined)
}

function splitModelVariant(model: string): readonly [string, string | undefined] {
  const hash = model.indexOf("#")
  if (hash === -1) return [model, undefined]
  return [model.slice(0, hash), model.slice(hash + 1) || undefined]
}

function pruneEmptyObjectPath(text: string, [rootKey, childKey]: readonly [string, string]) {
  const parsed: unknown = parse(text, [], { allowTrailingComma: true })
  if (!isRecord(parsed)) return text
  const root = parsed[rootKey]
  if (!isRecord(root)) return text
  const child = root[childKey]
  const emptyChild = isRecord(child) && Object.keys(child).length === 0
  const withoutChild = emptyChild ? editConfigJson(text, [rootKey, childKey], undefined) : text
  const remaining = Object.keys(root).filter((key) => key !== childKey || !emptyChild)
  return remaining.length === 0 ? editConfigJson(withoutChild, [rootKey], undefined) : withoutChild
}

function editConfigJson(text: string, jsonPath: string[], value: unknown) {
  if (value === undefined && !hasConfigPath(text, jsonPath)) return text
  return applyEdits(text, modify(text, jsonPath, value, { formattingOptions: { tabSize: 2, insertSpaces: true } }))
}

function hasConfigPath(text: string, jsonPath: string[]) {
  let current: unknown = parse(text, [], { allowTrailingComma: true })
  for (const segment of jsonPath) {
    if (!isRecord(current) || !Object.hasOwn(current, segment)) return false
    current = current[segment]
  }
  return true
}
