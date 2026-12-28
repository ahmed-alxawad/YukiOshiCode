import { describe, expect } from "bun:test"
import { stat } from "node:fs/promises"
import { Effect } from "effect"
import { ShellMask } from "@yukioshi/core/shell/mask"
import { Environment } from "@yukioshi/core/environment/index"
import { ShellCapture } from "@yukioshi/core/shell/capture"
import { tmpdir } from "./fixture/tmpdir"
import { it } from "./lib/effect"

const token = "ghp_" + "a1B2".repeat(9)
const key = ["-----BEGIN PRIVATE KEY-----", ...Array.from({ length: 3000 }, () => "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC"), "-----END PRIVATE KEY-----"].join("\n")

const directory = Effect.acquireRelease(
  Effect.promise(() => tmpdir()),
  (dir) => Effect.promise(() => dir[Symbol.asyncDispose]()),
)

const capture = (chunks: ReadonlyArray<string>, options?: ShellMask.Options) =>
  Effect.gen(function* () {
    const file = `${(yield* directory).path}/sh_000000000000.out`
    yield* Effect.scoped(
      Effect.gen(function* () {
        const output = yield* ShellCapture.createLocalCapture(file, options)
        for (const chunk of chunks) yield* output.write(Buffer.from(chunk, "latin1"))
        yield* output.dispose()
        expect(yield* output.size()).toBe((yield* Effect.promise(() => stat(file))).size)
      }),
    )
    if (process.platform !== "win32") expect((yield* Effect.promise(() => stat(file))).mode & 0o777).toBe(0o600)
    return Buffer.from(yield* Effect.promise(() => Bun.file(file).bytes())).toString("latin1")
  })

describe("shell output masking", () => {
  it.live("masks a secret split over two chunks", () =>
    Effect.gen(function* () {
      const text = yield* capture([`one ${token.slice(0, 10)}`, `${token.slice(10)} two\n`, "last"])
      expect(text).toBe("one [REDACTED:github-token] two\nlast")
    }),
  )

  it.live("shows the words of an unfinished line, but not a value that is still arriving", () =>
    Effect.gen(function* () {
      const masker = ShellMask.create(undefined)
      expect(masker.push(Buffer.from("server starting")).toString()).toBe("server ")
      expect(masker.push(Buffer.from("\nrun --password ")).toString()).toBe("starting\n")
      expect(masker.push(Buffer.from("hunter22 now")).toString()).toBe("")
      expect(masker.end().toString()).toBe("run --password [REDACTED:password] now")
    }),
  )

  it.live("masks a long private key block and keeps what follows", () =>
    Effect.gen(function* () {
      const all = `before\n${key}\nafter\n`
      const chunks = Array.from({ length: Math.ceil(all.length / 1000) }, (_, i) => all.slice(i * 1000, i * 1000 + 1000))
      const text = yield* capture(chunks)
      expect(text).not.toContain("MIIEvQ")
      expect(text).toContain("before\n[REDACTED:private-key]")
      expect(text).toEndWith("\nafter\n")
    }),
  )

  it.live("masks a secret inside one very long line, holding back a bounded amount", () =>
    Effect.gen(function* () {
      const masker = ShellMask.create(undefined)
      let written = ""
      let held = 0
      let read = 0
      const line = "word ".repeat(13_000) + token + " word".repeat(30_000)
      for (let i = 0; i < line.length; i += 4096) {
        read += Math.min(4096, line.length - i)
        written += masker.push(Buffer.from(line.slice(i, i + 4096))).toString()
        held = Math.max(held, read - written.length)
      }
      written += masker.end().toString()
      expect(written).toBe(line.replace(token, "[REDACTED:github-token]"))
      expect(held).toBeLessThan(80 * 1024)
    }),
  )

  it.live("leaves the output as it is when the user turned masking off, and binary output always", () =>
    Effect.gen(function* () {
      expect(yield* capture([`${token}\n`], { enabled: false })).toBe(`${token}\n`)
      expect(yield* capture(["\xff\x00\xfe\n\x80"])).toBe("\xff\x00\xfe\n\x80")
    }),
  )

  it.live("rewrites a file another process wrote", () =>
    Effect.gen(function* () {
      const file = `${(yield* directory).path}/sh_000000000000.out`
      const long = "plain line\n".repeat(30_000)
      yield* Effect.promise(() => Bun.write(file, `${long}${token}\n`))
      const size = yield* ShellMask.file(Environment.localFiles, file, undefined)
      const text = yield* Effect.promise(() => Bun.file(file).text())
      expect(text).toBe(`${long}[REDACTED:github-token]\n`)
      expect(size).toBe(text.length)
      expect(yield* ShellMask.file(Environment.localFiles, file, undefined)).toBeUndefined()
    }),
  )

  it.live("masks a bearer token whose keyword ends one write", () =>
    Effect.gen(function* () {
      const text = yield* capture(["X-Auth: Bearer ", "abcdefghijklmnopqrstuvwxyz0123\n"])
      expect(text).not.toContain("abcdefghijklmnop")
      expect(text).toContain("X-Auth:")
    }),
  )

  // A file that cannot be read for masking cannot be shown to be clean, so it is removed as a failed rewrite is.
  it.live("removes a shell output file that cannot be read for masking", () =>
    Effect.gen(function* () {
      const file = `${(yield* directory).path}/sh_000000000001.out`
      yield* Effect.promise(() => Bun.write(file, `${token}\n`))
      const unreadable = {
        ...Environment.localFiles,
        read: () => Effect.fail(new Error("read failed")),
      } as unknown as Environment.Files
      expect(yield* ShellMask.file(unreadable, file, undefined)).toBeUndefined()
      expect(yield* Effect.promise(() => Bun.file(file).exists())).toBe(false)
    }),
  )
})
