import { describe, expect, test } from "bun:test"
import { Logging } from "@yukioshi/util/observability/logging"
import { Redact } from "../src/redact.js"
import { RedactStream } from "../src/redact-stream.js"

const key = [
  "-----BEGIN PRIVATE KEY-----",
  "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj",
  "MzEfYyjiWA4R4/M2bS1GB4t7NXp98C3SC6dVMvDuictGeurT8jNbvJZHtCSuYEvu",
  "-----END PRIVATE KEY-----",
].join("\n")

// Writes each piece as it comes and returns everything the masker wrote, including what `end` writes.
function run(pieces: readonly string[]) {
  const masker = RedactStream.forText()
  const written = pieces.map((piece) => masker.push(piece)).join("") + masker.end()
  return written
}

describe("RedactStream", () => {
  test("a private key read line by line is masked as one block", () => {
    const written = run(key.split("\n").map((line) => `${line}\n`))
    expect(written).not.toContain("MIIEvQ")
    expect(written).not.toContain("MzEfYy")
    expect(written).toBe("[REDACTED:private-key]\n")
  })

  test("text around a key block is written in full", () => {
    const written = run([`before\n${key}\n`, "after\n"])
    expect(written).toBe("before\n[REDACTED:private-key]\nafter\n")
  })

  test("a secret split across two reads is masked", () => {
    const token = `ghp_${"a1B2".repeat(9)}`
    const written = run([`token: ${token.slice(0, 7)}`, `${token.slice(7)} done\n`])
    expect(written).not.toContain(token.slice(0, 12))
    expect(written).toContain("done\n")
  })

  test("a bearer token whose keyword ends a read is masked", () => {
    const written = run(["X-Auth: Bearer ", "abcdefghijklmnopqrstuvwxyz0123\n"])
    expect(written).not.toContain("abcdefghijklmnop")
    expect(written).toContain("X-Auth:")
  })

  test("ordinary lines are written as they arrive, not held until the end", () => {
    const masker = RedactStream.forText()
    expect(masker.push("compiling 3 files\n")).toBe("compiling 3 files\n")
    expect(masker.push("done in 2s\n")).toBe("done in 2s\n")
    expect(masker.end()).toBe("")
    expect(masker.changed()).toBe(false)
  })

  test("a key block that never ends does not swallow the text that follows its lines", () => {
    const written = run(["-----BEGIN PRIVATE KEY-----\n", "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n", "exit code 2\n"])
    expect(written).not.toContain("MIIEvQ")
    expect(written).toContain("exit code 2\n")
  })

  test("an over-long line keeps a secret whole across the cut", () => {
    const token = `ghp_${"a1B2".repeat(9)}`
    const line = `${"word ".repeat(20_000)}${token} ${"word ".repeat(20_000)}\n`
    const pieces = Array.from({ length: Math.ceil(line.length / 4096) }, (_, index) => line.slice(index * 4096, index * 4096 + 4096))
    const written = run(pieces)
    expect(written).not.toContain(token.slice(0, 20))
    expect(written.endsWith(" word \n")).toBe(true)
  })
})

describe("scrubKnown", () => {
  test("a registered secret is removed in its JSON-escaped form too", () => {
    const secret = 'gateway"key-1234567890'
    Redact.registerSecret(secret)
    const logged = JSON.stringify({ message: `request failed with ${secret}` })
    expect(Redact.scrubKnown(logged)).not.toContain("gateway")
  })

  test("a bearer token is removed whatever the case of the keyword", () => {
    expect(Redact.scrubKnown("authorization: bearer abcdefghijklmnopqrstuvwx")).not.toContain("abcdefghijklmnop")
  })

  test("key lines escaped as one JSON string are masked after a placeholder", () => {
    const escaped = "[REDACTED:private-key]\\r\\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\\r\\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCZ1\""
    expect(Redact.mask(escaped)).not.toContain("MIIEvQ")
  })
})

// The CLI logs before the plugins start. Importing the redaction module installs the default log filter.
test("a log line is masked from the moment the redaction module is loaded", () => {
  const token = `ghp_${"a1B2".repeat(9)}`
  expect(Logging.maskText(`request failed with ${token}`)).not.toContain(token)
})

const TOKEN = `ghp_${"a1B2".repeat(9)}`

test("the last line of a key shorter than a body line is masked when END follows it", () => {
  const written = run(["-----BEGIN PRIVATE KEY-----\n", "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj\n", "AB==\n", "-----END PRIVATE KEY-----\n", "after\n"])
  expect(written).not.toContain("AB==")
  expect(written).toBe("[REDACTED:private-key]\nafter\n")
})

// Limits of the masker: HOLD and twice HOLD. A token placed at every offset around them is never written in clear.
test("a token at every offset around the hold limits is never written in clear", () => {
  const holdLimit = 64 * 1024
  for (const limit of [holdLimit, 2 * holdLimit]) {
    for (let offset = limit - 60; offset <= limit + 60; offset += 7) {
      const text = `${"word ".repeat(Math.ceil(offset / 5)).slice(0, offset - 1)} ${TOKEN} tail words\n`
      const pieces = Array.from({ length: Math.ceil(text.length / 4096) }, (_, index) => text.slice(index * 4096, index * 4096 + 4096))
      const written = run(pieces)
      expect(written).not.toContain(TOKEN.slice(0, 24))
      expect(written).toBe(Redact.scrubKnown(Redact.mask(text)))
    }
  }
})

test("a token inside a line with no spaces, over the hold limit, is never written in clear", () => {
  // Dots end a word for the redaction rules but are not spaces, so the line has no whitespace at all.
  const filler = "x7Qk9mZp2LrT8vNc.".repeat(16_000)
  const text = `${filler.slice(0, 120_000)}.${TOKEN}.${filler.slice(0, 40_000)}\n`
  const pieces = Array.from({ length: Math.ceil(text.length / 4096) }, (_, index) => text.slice(index * 4096, index * 4096 + 4096))
  expect(run(pieces)).not.toContain(TOKEN.slice(0, 24))
})

// Seeded so that a failure can be replayed. Random text with secrets, cut at random places, must mask the same as the
// whole text at once.
function random(seed: number) {
  let state = seed
  return () => {
    state = (state * 1103515245 + 12345) & 0x7fffffff
    return state / 0x7fffffff
  }
}

test("streamed masking of random text with secrets equals masking the whole text", () => {
  const next = random(20261226)
  const pick = <T>(items: readonly T[]) => items[Math.floor(next() * items.length)]!
  const alphabet = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+/"
  const base64 = (length: number) => Array.from({ length }, () => pick([...alphabet])).join("")
  const piece = () =>
    pick([
      () => `${pick(["compile", "done", "error", "exit", "warn"])} `,
      () => `${pick(["ok", "line", "value=3", "a b c"])}\n`,
      () => `${TOKEN} `,
      () => `token=${base64(30)}\n`,
      () => `Authorization: Bearer ${base64(24)}\n`,
      () => `-----BEGIN PRIVATE KEY-----\n${Array.from({ length: 1 + Math.floor(next() * 4) }, () => `${base64(60)}\n`).join("")}-----END PRIVATE KEY-----\n`,
      () => "\n",
    ])()
  for (let round = 0; round < 120; round++) {
    const parts = Array.from({ length: 5 + Math.floor(next() * 40) }, piece)
    const whole = parts.join("")
    const pieces: string[] = []
    for (let at = 0; at < whole.length; ) {
      const size = 1 + Math.floor(next() * 300)
      pieces.push(whole.slice(at, at + size))
      at += size
    }
    expect(run(pieces)).toBe(Redact.scrubKnown(Redact.mask(whole)))
  }
})

// A line with no whitespace has no word cut, so the masker must cut at a point that splits no secret. The token is placed
// at every offset around the hard limit, where the first cut that is forced falls.
test("a token placed around the hard limit of a line with no whitespace is never written in clear", () => {
  const filler = "x7Qk9mZp2LrT8vNc.".repeat(10_000)
  const hardLimit = 2 * 64 * 1024
  // Pieces of 4 KiB: the masker first cuts a line when it passes the limit, so the offsets around that cut are tried.
  for (let offset = hardLimit + 4_096 - 30; offset <= hardLimit + 4_096 + 2; offset += 1) {
    const text = `${filler.slice(0, offset)}.${TOKEN}.${filler.slice(0, 20_000)}\n`
    const pieces = Array.from({ length: Math.ceil(text.length / 4096) }, (_, index) => text.slice(index * 4096, index * 4096 + 4096))
    expect(run(pieces)).not.toContain(TOKEN.slice(0, 24))
  }
}, 60_000)
