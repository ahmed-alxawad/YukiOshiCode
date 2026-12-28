export * as FileMutation from "./file-mutation.js"

import { createHash } from "node:crypto"
import { isUtf8 } from "node:buffer"
import { makeGlobalNode, makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Context, Effect, Layer, Schema } from "effect"
import { KeyedMutex } from "./effect/keyed-mutex.js"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Bom } from "@yukioshi/util/bom"
import { Environment } from "./environment/index.js"
import type { Files, FileType } from "./environment/index.js"
import { FileAccess } from "./file-access.js"
import { AbsolutePath } from "./schema.js"

export type Target = Pick<FileAccess.Target, "absolute" | "resource" | "environment">

export interface WriteInput {
  readonly target: Target
  readonly content: string | Uint8Array
}

export interface TextWriteInput {
  readonly target: Target
  readonly content: string
}

export interface WriteResult {
  readonly operation: "write"
  readonly target: string
  readonly resource: string
  readonly existed: boolean
}

export interface TextWriteResult extends WriteResult {
  readonly bom: boolean
}

export interface Interface {
  /**
   * Serialize a complete read/prepare/write mutation transaction by file. A typed path is located first, so it
   * names its machine when the text does.
   */
  readonly withLock: (
    targets: ReadonlyArray<Environment.Place | string>,
  ) => <A, E, R>(effect: Effect.Effect<A, E, R>) => Effect.Effect<A, E | Environment.Failed, R>
  readonly write: (input: WriteInput) => Effect.Effect<WriteResult, Environment.Failed>
  /** Add bytes to the end of a file, creating it when missing. */
  readonly append: (input: WriteInput) => Effect.Effect<WriteResult, Environment.Failed>
  /** Write text while retaining an existing UTF-8 BOM and emitting at most one BOM. */
  readonly writeTextPreservingBom: (
    input: TextWriteInput,
  ) => Effect.Effect<TextWriteResult, Environment.WrongKind | Environment.Failed>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/FileMutation") {}

export class InvalidUtf8Error extends Schema.TaggedError<InvalidUtf8Error>()("FileMutation.InvalidUtf8Error", {
  path: Schema.String,
}) {
  override get message() {
    return "file is not valid UTF-8. It was left unchanged because rewriting it as text would replace every byte that is not UTF-8 with U+FFFD; change it with a tool that preserves its bytes, or convert it to UTF-8 first"
  }
}

export const readText = Effect.fn("FileMutation.readText")(function* (files: Files, target: string) {
  return Bom.decodeBytes((yield* files.read(target)).bytes)
})

/** Read text that will be rewritten. Decoding replaces invalid bytes with U+FFFD, so such files are refused. */
export const readEditableText = Effect.fn("FileMutation.readEditableText")(function* (files: Files, target: string) {
  const bytes = (yield* files.read(target)).bytes
  if (!isUtf8(bytes)) return yield* new InvalidUtf8Error({ path: target })
  return Bom.decodeBytes(bytes)
})

export const readOptionalText = Effect.fn("FileMutation.readOptionalText")(function* (files: Files, target: string) {
  const result = yield* files.read(target).pipe(Effect.catchTag("Environment.NotFound", () => Effect.undefined))
  return result ? Bom.decodeBytes(result.bytes) : undefined
})

/**
 * What a file tool showed before asking, or before writing when nothing was asked: the path itself (a symlink is not
 * followed) and, when its text was read, a digest of that text. Compared again just before the write.
 */
export interface State {
  readonly kind: FileType | "missing"
  /** Where a symlink points, when the backend can resolve it. */
  readonly link?: string
  /** Undefined when no text was read, so the text is not part of the comparison. */
  readonly digest?: string
}

export const digestText = (text: { readonly text: string; readonly bom: boolean }) =>
  createHash("sha256").update(Bom.join(text.text, text.bom)).digest("hex")

/** The path's own state, without reading its content. */
export const entryOf = Effect.fn("FileMutation.entryOf")(function* (files: Files, target: string) {
  const info = yield* files.stat(target).pipe(Effect.catchTag("Environment.NotFound", () => Effect.undefined))
  if (!info) return { kind: "missing" } satisfies State
  const link =
    info.type === "symlink" && files.realpath
      ? yield* files.realpath(target).pipe(Effect.orElseSucceed(() => undefined))
      : undefined
  return { kind: info.type, link } satisfies State
})

/**
 * The path's state with the digest of its text, when it is a file or a symlink to one. A text that exists but cannot
 * be read fails rather than leaving the digest out, so the caller never mistakes it for an unchanged file.
 */
export const stateOf = Effect.fn("FileMutation.stateOf")(function* (files: Files, target: string) {
  const entry = yield* entryOf(files, target)
  if (entry.kind !== "file" && entry.kind !== "symlink") return entry
  const text = yield* readOptionalText(files, target)
  return { ...entry, digest: text && digestText(text) } satisfies State
})

/**
 * Whether the file is still in the state it was shown in. When the shown state has a digest, the file must still
 * have that same digest: a file that is gone or no longer readable does not match.
 */
export const sameState = (shown: State, now: State) =>
  shown.kind === now.kind && shown.link === now.link && (shown.digest === undefined || shown.digest === now.digest)

export const syncTextBom = Effect.fn("FileMutation.syncTextBom")(function* (
  files: Files,
  target: string,
  bom: boolean,
) {
  const synced = Bom.syncBytes((yield* files.read(target)).bytes, bom)
  if (synced.bytes) yield* files.write(target, synced.bytes)
  return synced.text
})

/** Share transaction locks across Location graphs within the same host. */
class TransactionLocks extends Context.Service<TransactionLocks, KeyedMutex.KeyedMutex<string>>()(
  "@yukioshi/FileMutation.TransactionLocks",
) {}

const transactionLocksNode = makeGlobalNode({
  service: TransactionLocks,
  layer: Layer.effect(TransactionLocks, KeyedMutex.make<string>()),
  deps: [],
})

/**
 * Mutation locking is host-local and serializes cooperating YukiOshi
 * changes; external writes can still race.
 */
const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const access = yield* FileAccess.Service
    const transactionLocks = yield* TransactionLocks
    const locks = KeyedMutex.makeUnsafe<string>()
    const withLock: Interface["withLock"] = (targets) => (effect) =>
      Effect.gen(function* () {
        const places = yield* Effect.forEach(targets, (target) =>
          typeof target === "string" ? access.locate(target) : Effect.succeed(target),
        )
        return yield* [
          ...new Set(
            places.map((target) =>
              FileAccess.key({
                absolute: AbsolutePath.make(FSUtil.resolve(target.absolute)),
                environment: target.environment,
              }),
            ),
          ),
        ]
          .sort()
          .reduceRight((result, file) => transactionLocks.withLock(file)(result), effect)
      })
    const withTargetLock =
      (target: Target) =>
      <A, E, R>(effect: Effect.Effect<A, E, R>) =>
        locks.withLock(FileAccess.key(target))(Effect.uninterruptible(effect))

    const writeResult = (target: Target, existed: boolean): WriteResult => ({
      operation: "write",
      target: target.absolute,
      resource: target.resource,
      existed,
    })

    const put = (input: WriteInput, store: "write" | "append") =>
      withTargetLock(input.target)(
        Effect.gen(function* () {
          const existed = yield* input.target.environment.files.stat(input.target.absolute).pipe(
            Effect.as(true),
            Effect.catchTag("Environment.NotFound", () => Effect.succeed(false)),
          )
          yield* input.target.environment.files[store](
            input.target.absolute,
            typeof input.content === "string" ? new TextEncoder().encode(input.content) : input.content,
          )
          return writeResult(input.target, existed)
        }),
      )

    const write = Effect.fn("FileMutation.write")((input: WriteInput) => put(input, "write"))

    const append = Effect.fn("FileMutation.append")((input: WriteInput) => put(input, "append"))

    const writeTextPreservingBom = Effect.fn("FileMutation.writeTextPreservingBom")((input: TextWriteInput) =>
      withTargetLock(input.target)(
        Effect.gen(function* () {
          const next = Bom.split(input.content)
          const current = yield* input.target.environment.files
            .read(input.target.absolute, { offset: 0, length: 3 })
            .pipe(
              Effect.map((result) => result.bytes),
              Effect.catchTag("Environment.NotFound", () => Effect.undefined),
            )
          const bom = Boolean(current && Bom.has(current)) || next.bom
          yield* input.target.environment.files.write(
            input.target.absolute,
            new TextEncoder().encode(Bom.join(next.text, bom)),
          )
          return { ...writeResult(input.target, current !== undefined), bom }
        }),
      ),
    )

    return Service.of({ withLock, write, append, writeTextPreservingBom })
  }),
)

export const node = makeLocationNode({ service: Service, layer, deps: [FileAccess.node, transactionLocksNode] })

/**
 * Deferred until the corresponding integrations exist.
 */
// TODO: Publish watcher/file-edit events after watcher integration exists.
// TODO: Add snapshots / undo after snapshot design exists.
// TODO: Notify LSP and collect diagnostics after LSP runtime exists.
// TODO: Design multi-file transactions / rollback if patch needs atomic edits.
// Until then, edits are sequential and report partial application.
// TODO: Define crash recovery and idempotency for side effects between Tool.Called and durable settlement.
