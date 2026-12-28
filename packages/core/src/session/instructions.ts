export * as SessionInstructions from "./instructions.js"

import path, { type PlatformPath } from "path"
import { Context, Effect, Layer, Option, Ref, Result, Schema } from "effect"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { comparablePathKey, containsDirectory, sameDirectory } from "@yukioshi/util/path"
import { Bus } from "../bus.js"
import { Database } from "../database/database.js"
import { Environment } from "../environment/index.js"
import { EnvironmentPath } from "../environment/path.js"
import type { FileAccess } from "../file-access.js"
import { InstructionDiscovery } from "../instruction-discovery.js"
import { InstructionTrust } from "../project/instruction-trust.js"
import { InstructionRules } from "../instruction-rules.js"
import { Instructions } from "../instructions/index.js"
import { Location } from "../location.js"
import { SessionEvent } from "./event.js"
import { MessageDecodeError } from "./error.js"
import { SessionHistory } from "./history.js"
import { SessionMessage } from "./message.js"
import { SessionSchema } from "./schema.js"

// Guidance belongs in context; a file this large is not guidance, so it is skipped instead of crowding out history.
export const MAX_BYTES = 512 * 1024
// A rule file is injected into context once per session, so it is held to a much smaller size than AGENTS.md; a
// repository with many rule files only gets the first few (sorted by name) so one folder cannot flood the prompt.
const MAX_RULE_BYTES = 32 * 1024
const MAX_RULE_FILES = 32
const decoder = new TextDecoder()

const InjectedMetadata = Schema.Struct({
  instruction: Schema.Struct({ paths: Schema.Array(Schema.String) }),
})

export interface Interface {
  readonly discover: (input: {
    readonly sessionID: SessionSchema.ID
    readonly target: FileAccess.Target
    readonly workingDirectory: { readonly absolute: string; readonly environment: Environment.Interface }
    readonly isDirectory: boolean
    readonly names: ReadonlyArray<string>
  }) => Effect.Effect<void, MessageDecodeError>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/SessionInstructions") {}

/** Walks upward from `start` via `rules`, stopping inclusively at `stop` (when given) or the filesystem root. */
export function ancestors(start: string, stop: string | undefined, rules: PlatformPath): string[] {
  const dirs: string[] = []
  let current = start
  while (true) {
    dirs.push(current)
    if (stop !== undefined && sameDirectory(current, stop)) break
    const parent = rules.dirname(current)
    if (parent === current) break
    current = parent
  }
  return dirs
}

export const readFile = (
  environment: Pick<Environment.Interface, "files" | "available">,
  target: string,
  displayPath = target,
): Effect.Effect<InstructionDiscovery.File | Instructions.Unavailable | undefined> =>
  !environment.available
    ? Effect.undefined
    : // One bounded read follows symlinks and rejects oversized targets before decoding.
      Effect.result(environment.files.read(target, { offset: 0, length: MAX_BYTES + 1 })).pipe(
        Effect.map((file) => {
          if (Result.isFailure(file))
            return file.failure._tag === "Environment.Failed" && !isAccessDenied(file.failure.cause)
              ? Instructions.unavailable
              : undefined
          if (file.success.info.size > MAX_BYTES || file.success.bytes.byteLength > MAX_BYTES) return undefined
          return new InstructionDiscovery.File({
            path: displayPath,
            content: decoder.decode(file.success.bytes),
          })
        }),
      )

/**
 * Whether a file that lies in one of the project's folders is a link to somewhere outside all of them. A repository
 * must not load such a file as instructions: it would send whatever the link points to (a key, a token) to the model.
 */
export const linksOutside = Effect.fnUntraced(function* (
  fs: FSUtil.Interface,
  roots: ReadonlyArray<string>,
  file: string,
) {
  // Outside a repository the project folder may be the filesystem root, which confines nothing.
  const folders = roots.filter((root) => !sameDirectory(path.dirname(root), root))
  if (!folders.some((root) => containsDirectory(root, file))) return false
  const real = yield* fs.resolve(file)
  const realFolders = yield* Effect.forEach(folders, (root) => fs.resolve(root))
  return !realFolders.some((root) => containsDirectory(root, real))
})

/** Reads candidate paths in priority order; returns the first found file, `unavailable`, or `undefined`. */
export const readFirst = (
  environment: Pick<Environment.Interface, "files" | "available">,
  targets: ReadonlyArray<string>,
  formatPath: (filepath: string) => string = (filepath) => filepath,
): Effect.Effect<InstructionDiscovery.File | Instructions.Unavailable | undefined> =>
  Effect.forEach(targets, (target) => readFile(environment, target, formatPath(target)), {
    concurrency: "unbounded",
  }).pipe(Effect.map((outcomes) => outcomes.find((outcome) => outcome !== undefined)))

/** Walks upward through `environment.files`, picking the highest-priority instruction file per directory. */
export const discoverUp = Effect.fn("SessionInstructions.discoverUp")(function* (options: {
  readonly environment: Pick<Environment.Interface, "files" | "path" | "available">
  readonly start: string
  readonly stop?: string
  readonly names: ReadonlyArray<string>
  readonly exclude?: ReadonlySet<string>
  readonly formatPath?: (filepath: string) => string
}) {
  const outcomes = yield* Effect.forEach(
    ancestors(options.start, options.stop, options.environment.path),
    (dir) =>
      readFirst(
        options.environment,
        options.names
          .map((name) => options.environment.path.join(dir, name))
          .filter((target) => !options.exclude?.has(target)),
        options.formatPath,
      ),
    { concurrency: "unbounded" },
  )
  return {
    files: outcomes.filter((item): item is InstructionDiscovery.File => item instanceof InstructionDiscovery.File),
    unavailable: outcomes.some((item) => item === Instructions.unavailable),
  }
})

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    const database = yield* Database.Service
    const environment = yield* Environment.Service
    const fs = yield* FSUtil.Service
    const global = yield* Global.Service
    const location = yield* Location.Service
    const root = environment.local
      ? yield* fs.resolve(location.project.directory)
      : environment.path.resolve(location.project.directory)
    // In-memory claim guards concurrent same-step reads; released on settle so compaction/revert re-injects.
    const inFlight = yield* Ref.make<Map<SessionSchema.ID, Set<string>>>(new Map())

    // Claims keys for one session; returns the ones this read now owns. Pair with `release`.
    const claim = (sessionID: SessionSchema.ID, keys: ReadonlyArray<string>) =>
      Ref.modify(inFlight, (map) => {
        const existing = map.get(sessionID) ?? new Set<string>()
        const newlyClaimed = keys.filter((key) => !existing.has(key))
        if (newlyClaimed.length === 0) return [newlyClaimed, map] as const
        const next = new Map(map)
        next.set(sessionID, new Set([...existing, ...newlyClaimed]))
        return [newlyClaimed, next] as const
      })
    const release = (sessionID: SessionSchema.ID, keys: ReadonlyArray<string>) =>
      Ref.update(inFlight, (map) => {
        const existing = map.get(sessionID)
        if (!existing) return map
        const remaining = new Set([...existing].filter((key) => !keys.includes(key)))
        const next = new Map(map)
        if (remaining.size === 0) next.delete(sessionID)
        else next.set(sessionID, remaining)
        return next
      })

    // Path-scoped rules: a rule file in `.yukioshi/rules/` of the project, or `rules/` of the user's config folder,
    // is injected once a file read matches its `paths`. Read the same way as AGENTS.md: a link that leaves its folder
    // is skipped and the size limit applies. Only this machine's Location environment has rules.
    const discoverRules = Effect.fn("SessionInstructions.discoverRules")(function* (
      input: Parameters<Interface["discover"]>[0],
    ) {
      if (input.isDirectory || !environment.local || input.target.environment.id !== environment.id) return
      const file = yield* fs.resolve(input.target.absolute)
      const inside = containsDirectory(root, file)
      const relative = (inside ? path.relative(root, file) : file).replaceAll("\\", "/")
      // A project's rules are read only for a file inside the project (the folder is listed only then), and only
      // once the project is trusted. The user's own rules are read either way.
      const untrusted = yield* InstructionTrust.blocks(location, global.state, file, environment.local)
      const folders = [
        ...(inside && !untrusted ? [path.join(root, ".yukioshi", "rules")] : []),
        path.join(global.config, "rules"),
      ]
      const candidates = (yield* Effect.forEach(
        folders,
        (folder) =>
          fs
            .scan("*.md", { cwd: folder, absolute: true, include: "file" })
            .pipe(Effect.orElseSucceed(() => [] as string[])),
        { concurrency: "unbounded" },
      ))
        .flat()
        .toSorted()
        .slice(0, MAX_RULE_FILES)
      const matched = yield* Effect.forEach(
        candidates,
        (candidate) =>
          linksOutside(fs, [root, global.config], candidate).pipe(
            Effect.flatMap((escapes) => (escapes ? Effect.succeed(undefined) : readFile(environment, candidate))),
            Effect.map((found) => {
              if (!(found instanceof InstructionDiscovery.File)) return undefined
              if (found.content.length > MAX_RULE_BYTES) return undefined
              const rule = InstructionRules.parse(found.content)
              if (!rule || !InstructionRules.matches(rule, relative)) return undefined
              return new InstructionDiscovery.File({ path: candidate, content: rule.body })
            }),
          ),
        { concurrency: "unbounded" },
      )
      const found = matched.filter((item): item is InstructionDiscovery.File => item !== undefined)
      if (found.length === 0) return

      // Each rule is injected once per session. The claim comes first, as in discoverAncestors: a read releases its
      // claim only after its synthetic row is written, so a read that claims later always finds that row in history.
      // Reading the ledger before claiming let two parallel reads both see no row and inject the same rule twice.
      const owned = yield* claim(
        input.sessionID,
        found.map((item) => normalizeKey(item.path)),
      )
      if (owned.length === 0) return
      yield* Effect.gen(function* () {
        const alreadyInjected = yield* previouslyInjected(database.db, input.sessionID)
        const files = found.filter(
          (item) => owned.includes(normalizeKey(item.path)) && !alreadyInjected.has(normalizeKey(item.path)),
        )
        if (files.length === 0) return
        yield* bus.publish(SessionEvent.Synthetic, {
          sessionID: input.sessionID,
          text: InstructionDiscovery.render(files),
          description: `Loaded ${files.map((item) => describePath(root, item.path, environment.path)).join(", ")}`,
          metadata: { instruction: { paths: files.map((item) => item.path) } },
        })
      }).pipe(Effect.ensuring(release(input.sessionID, owned)))
    })

    const discoverAncestors = Effect.fn("SessionInstructions.discoverAncestors")(function* (
      input: Parameters<Interface["discover"]>[0],
    ) {
      const targetEnv = input.target.environment
      // Skip external reads on this Location's environment; paired-machine reads still walk their ancestors.
      if (targetEnv.id === environment.id && input.target.externalDirectory !== undefined) return
      const rules = targetEnv.path
      const resolve = (value: string) => (targetEnv.local ? fs.resolve(value) : Effect.succeed(rules.resolve(value)))
      const resolved = yield* resolve(input.target.absolute)
      // Instruction files of an untrusted project are not read for a file inside it (the read tool calls this).
      if (yield* InstructionTrust.blocks(location, global.state, resolved, targetEnv.local)) return
      const start = input.isDirectory ? resolved : rules.dirname(resolved)
      // Stop exclusive of the active cwd on the target environment and (on this Location's
      // environment) the Location root, both already covered by initial/cwd instructions.
      // For paired-machine reads inside that machine's home directory, stop inclusively at home.
      const exclusiveStop =
        targetEnv.id === input.workingDirectory.environment.id
          ? yield* resolve(input.workingDirectory.absolute)
          : undefined
      const resolvedLocation = targetEnv.id === environment.id ? yield* resolve(location.directory) : undefined
      const home =
        targetEnv.id !== environment.id && targetEnv.home
          ? yield* targetEnv.home.pipe(Effect.catchCause(() => Effect.undefined))
          : undefined
      const resolvedHome = home ? yield* resolve(home) : undefined
      const inclusiveStop =
        resolvedHome !== undefined && containsDirectory(resolvedHome, start) ? resolvedHome : undefined
      const format = (filepath: string) =>
        targetEnv.id === environment.id ? filepath : EnvironmentPath.format(targetEnv.id, filepath)
      const isExcluded = (dir: string) =>
        (exclusiveStop !== undefined && containsDirectory(dir, exclusiveStop)) ||
        (resolvedLocation !== undefined && containsDirectory(dir, resolvedLocation))
      const walked: string[] = []
      let current = start
      while (true) {
        if (isExcluded(current)) break
        walked.push(current)
        if (inclusiveStop !== undefined && sameDirectory(current, inclusiveStop)) break
        const parent = rules.dirname(current)
        if (parent === current) break
        current = parent
      }
      // If the read file itself is the top-priority instruction in its directory, skip that directory so we
      // neither re-inject it nor fall back to CLAUDE.md in the same directory.
      const dirs = walked
        .filter(
          (dir) =>
            input.isDirectory || input.names.length === 0 || !sameDirectory(rules.join(dir, input.names[0]), resolved),
        )
        .map((dir) => ({ dir, key: normalizeKey(format(dir)) }))
      if (dirs.length === 0) return

      const claimed = yield* Ref.modify(inFlight, (map) => {
        const existing = map.get(input.sessionID) ?? new Set<string>()
        const newlyClaimed = dirs.filter((entry) => !existing.has(entry.key))
        if (newlyClaimed.length === 0) return [newlyClaimed, map]
        const next = new Map(map)
        next.set(input.sessionID, new Set([...existing, ...newlyClaimed.map((entry) => entry.key)]))
        return [newlyClaimed, next]
      })
      if (claimed.length === 0) return

      yield* Effect.gen(function* () {
        const alreadyInjected = yield* previouslyInjected(database.db, input.sessionID)
        // Skip already-injected files and lower-priority fallbacks before hitting the wire, while still
        // probing higher-priority names (e.g. a newly created AGENTS.md above a previously injected CLAUDE.md).
        const pending = claimed
          .map((entry) => {
            const injected = input.names.findIndex((name) =>
              alreadyInjected.has(normalizeKey(format(rules.join(entry.dir, name)))),
            )
            return (injected < 0 ? input.names : input.names.slice(0, injected))
              .map((name) => rules.join(entry.dir, name))
              .filter((target) => input.isDirectory || !sameDirectory(target, resolved))
          })
          .filter((targets) => targets.length > 0)
        if (pending.length === 0) return
        const outcomes = yield* Effect.forEach(pending, (targets) => readFirst(targetEnv, targets, format), {
          concurrency: "unbounded",
        })
        const readable = outcomes.filter(
          (item): item is InstructionDiscovery.File => item instanceof InstructionDiscovery.File,
        )
        if (targetEnv.id === environment.id && targetEnv.local) {
          const roots = [location.directory, location.project.directory]
          const escaping = yield* Effect.forEach(readable, (file) => linksOutside(fs, roots, file.path))
          for (let index = readable.length - 1; index >= 0; index--) if (escaping[index]) readable.splice(index, 1)
        }
        if (readable.length === 0) return
        // Publish directly rather than through Session.synthetic to avoid a LocationServiceMap layer cycle.
        yield* bus.publish(SessionEvent.Synthetic, {
          sessionID: input.sessionID,
          text: InstructionDiscovery.render(readable),
          description: `Loaded ${readable.map((file) => describePath(root, file.path, environment.path)).join(", ")}`,
          metadata: { instruction: { paths: readable.map((file) => file.path) } },
        })
      }).pipe(
        Effect.ensuring(
          Ref.update(inFlight, (map) => {
            const existing = map.get(input.sessionID)
            if (!existing) return map
            const keys = new Set(claimed.map((entry) => entry.key))
            const remaining = new Set([...existing].filter((key) => !keys.has(key)))
            const next = new Map(map)
            if (remaining.size === 0) {
              next.delete(input.sessionID)
              return next
            }
            next.set(input.sessionID, remaining)
            return next
          }),
        ),
      )
    })

    const discover = Effect.fn("SessionInstructions.discover")(function* (input: Parameters<Interface["discover"]>[0]) {
      yield* discoverAncestors(input)
      yield* discoverRules(input)
    })

    return Service.of({ discover })
  }),
)

function isAccessDenied(cause: unknown) {
  return (
    cause !== null &&
    typeof cause === "object" &&
    "code" in cause &&
    (cause.code === "EPERM" || cause.code === "EACCES")
  )
}

function normalizeKey(filepath: string) {
  const parsed = EnvironmentPath.parse(filepath)
  return parsed ? `${parsed.environment}:${comparablePathKey(parsed.path)}` : comparablePathKey(filepath)
}

function previouslyInjected(db: Database.Interface["db"], sessionID: SessionSchema.ID) {
  return Effect.gen(function* () {
    const history = yield* SessionHistory.synthetics(db, sessionID)
    return new Set(
      history
        .filter((message): message is SessionMessage.Synthetic => message.type === "synthetic")
        .flatMap(
          (message) =>
            Option.getOrUndefined(Schema.decodeUnknownOption(InjectedMetadata)(message.metadata))?.instruction.paths ??
            [],
        )
        .map(normalizeKey),
    )
  })
}

function describePath(root: string, filepath: string, rules: PlatformPath) {
  return !EnvironmentPath.parse(filepath) && containsDirectory(root, filepath)
    ? rules.relative(root, filepath)
    : filepath
}

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Bus.node, Database.node, Environment.node, FSUtil.node, Global.node, Location.node],
})
