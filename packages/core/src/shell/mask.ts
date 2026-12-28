// Secret masking for shell output files. The local capture masks while it writes; a file written by the process daemon
// or by a remote target is rewritten when its command has ended. Both go through `create`.
export * as ShellMask from "./mask.js"

import { isUtf8 } from "node:buffer"
import { Effect, Option } from "effect"
import type { Environment } from "../environment/index.js"
import { RedactStream } from "../redact-stream.js"
import { Redact } from "../redact.js"

export type Options = Parameters<typeof Redact.mask>[1]

const READ = 256 * 1024

/**
 * Masks a byte stream in pieces. The text is held as latin1, one character per byte, so that binary output passes
 * through unchanged; each piece is decoded as UTF-8 when it is valid for masking. `changed` tells whether anything
 * was masked.
 */
export function create(options: Options) {
  const masker = RedactStream.create(
    (latin1) => {
      const bytes = Buffer.from(latin1, "latin1")
      const encoding = isUtf8(bytes) ? "utf8" : "latin1"
      const text = bytes.toString(encoding)
      const masked = RedactStream.maskText(text, options)
      return masked === text ? latin1 : Buffer.from(masked, encoding).toString("latin1")
    },
    { holdWords: Boolean(options?.patterns?.length) },
  )
  const bytesOf = (text: string) => Buffer.from(text, "latin1")
  return {
    push: (chunk: Uint8Array) =>
      bytesOf(masker.push(Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength).toString("latin1"))),
    end: () => bytesOf(masker.end()),
    changed: masker.changed,
  }
}

/**
 * Rewrites a finished output file with its secrets masked, reading it in pieces. Returns the new size when the file
 * changed. A file that cannot be masked is removed rather than kept readable.
 */
export const file = Effect.fnUntraced(function* (files: Environment.Files, target: string, options: Options) {
  // With masking off the file is not even read: a remote one would cross the link.
  if (options?.enabled === false) return undefined
  // The name still matches the output file pattern, so the retention sweep removes a leftover.
  const temporary = target.replace(/\.out$/, ".mask.out")
  const pass = Effect.fnUntraced(function* (write?: (bytes: Buffer) => Effect.Effect<void, Environment.Failed>) {
    const masker = create(options)
    let offset = 0
    let size = 0
    const put = Effect.fnUntraced(function* (bytes: Buffer) {
      size += bytes.length
      if (write && bytes.length > 0) yield* write(bytes)
    })
    while (true) {
      const { bytes, info } = yield* files.read(target, { offset, length: READ })
      offset += bytes.length
      yield* put(masker.push(bytes))
      if (bytes.length === 0 || offset >= info.size) break
    }
    yield* put(masker.end())
    return { size, changed: masker.changed() }
  })
  // A pass that fails cannot show the file is clean, so it is removed, as a rewrite that fails is below.
  const found = yield* pass().pipe(
    Effect.map(Option.some),
    Effect.catch((error) =>
      Effect.logWarning("failed to read a shell output file to mask it; removing it", { file: target, error }).pipe(
        Effect.andThen(files.remove(target).pipe(Effect.ignore)),
        Effect.as(Option.none<{ readonly size: number; readonly changed: boolean }>()),
      ),
    ),
  )
  if (Option.isNone(found) || !found.value.changed) return undefined
  return yield* Effect.gen(function* () {
    yield* files.write(temporary, new Uint8Array())
    const written = yield* pass((bytes) => files.append(temporary, bytes))
    yield* files.move(temporary, target)
    return written.size
  }).pipe(
    Effect.catch((error) =>
      Effect.logWarning("failed to mask a shell output file; removing it", { file: target, error }).pipe(
        Effect.andThen(files.remove(temporary).pipe(Effect.ignore)),
        Effect.andThen(files.remove(target).pipe(Effect.ignore)),
        Effect.as(0),
      ),
    ),
  )
})
