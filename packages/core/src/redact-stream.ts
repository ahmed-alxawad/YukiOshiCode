// The one masker for text that arrives in pieces: shell output, MCP server stderr. Redact.mask only sees a secret whose
// whole text is in one string, so the masker holds back what could still become a secret (an unfinished line, a
// private key block whose END line has not arrived, an over-long line up to HOLD) and writes everything else at once.
export * as RedactStream from "./redact-stream.js"

import { Redact } from "./redact.js"

export type Options = Parameters<typeof Redact.mask>[1]

/** Most text held back for a secret that may continue in the next piece, in characters. */
export const HOLD = 64 * 1024
/** How much of an over-long line stays back, so that a cut never sits inside a secret that started earlier. */
const OVERLAP = 4 * 1024
/** Cut points tried in an over-long line; each one masks its two halves to check that no secret was split. */
const CUT_CANDIDATES = 8
/** Evenly spread cut points tried when no whitespace gives a safe cut, so a long run of text is not held forever. */
const SPREAD_CANDIDATES = 16
const SPREAD_STEP = 4 * 1024

const KEY_BEGIN = /-----BEGIN [A-Z0-9 ]{0,40}PRIVATE KEY(?: BLOCK)?-----/g
const KEY_END = /-----END [A-Z0-9 ]{0,40}PRIVATE KEY(?: BLOCK)?-----/
// A line of a key body: base64 characters only, with a digit or + or /, so that ordinary words are not key material.
const KEY_BODY = /^(?=[A-Za-z0-9+/]*[0-9+/])[A-Za-z0-9+/]{8,}={0,2}$/
// The last body line of a key may be shorter; it is key material only when the END line follows it.
const SHORT_BODY = /^[A-Za-z0-9+/]+={0,2}$/
// Secrets that span spaces: `Bearer <token>` and `-u user:password`. A line holding one is written only at its end.
// A line that may sit inside a key block without being key material: a `Name: value` header, or a blank line.
const KEY_HEADER = /^(?:[A-Za-z-]+:\s.*|)$/
const SPANNING_SECRET = /bearer|(?:^|\s)-[up](?:\s|$)/i

/** Masks one piece of text with the redaction defaults plus the registered secrets. */
export function maskText(text: string, options?: Options) {
  return Redact.scrubKnown(Redact.mask(text, options))
}

/** A masker for plain text pieces, such as the stderr of a child process. */
export function forText(options?: Options) {
  return create((text) => maskText(text, options), { holdWords: Boolean(options?.patterns?.length) })
}

/**
 * Masks text that arrives in pieces. `mask` masks one piece of text that holds no unfinished secret. Pushed text
 * comes back masked, possibly later, as the masker decides what is safe to write. `end` writes what is left.
 * `holdWords` keeps every unfinished line back, for custom patterns that may match across spaces.
 */
export function create(mask: (text: string) => string, { holdWords = false }: { readonly holdWords?: boolean } = {}) {
  let pending = ""
  let insideKey = false
  let changed = false

  // A piece that ends a line keeps its line break, even where a masked block took the break with it.
  const write = (text: string) => {
    const masked = mask(text)
    if (masked === text) return masked
    changed = true
    return text.endsWith("\n") && !masked.endsWith("\n") ? `${masked}\n` : masked
  }

  // Where the last private key block starts, while its END line has not arrived.
  // An END line counts only once its line break has arrived, so that a block is never cut inside its END line.
  const openKey = () => {
    const start = [...pending.matchAll(KEY_BEGIN)].at(-1)?.index
    if (start === undefined) return undefined
    const end = KEY_END.exec(pending.slice(start))
    if (end && pending.indexOf("\n", start + end.index + end[0].length) !== -1) return undefined
    return start
  }

  // Inside a block that was written masked, its body lines are dropped. The first line that is neither body nor END
  // ends the block and is kept, so text after a block that was cut short still reaches the reader.
  const dropKeyBody = (last: boolean) => {
    while (insideKey) {
      const newline = pending.indexOf("\n")
      if (newline === -1 && !last && pending.length <= HOLD) return
      const end = newline === -1 ? pending.length : newline + 1
      const line = pending.slice(0, end)
      if (SHORT_BODY.test(line.trim())) {
        const next = pending.indexOf("\n", end)
        if (next === -1 && !last) return
        if (next !== -1 && KEY_END.test(pending.slice(end, next))) {
          pending = pending.slice(end)
          continue
        }
      }
      if (KEY_END.test(line)) {
        // The END line is gone, its line break stays so that the text after the block keeps its own line.
        insideKey = false
        pending = (line.endsWith("\n") ? "\n" : "") + pending.slice(end)
        continue
      }
      if (!KEY_BODY.test(line.trim())) {
        insideKey = false
        return
      }
      pending = pending.slice(end)
    }
  }

  // The line start where an open key block stops: the first complete line after its BEGIN line that is neither key
  // material nor a header. A block without an END line ends there, and the text after it is ordinary text again.
  const blockEnd = (begin: number) => {
    let start = pending.indexOf("\n", begin)
    if (start === -1) return undefined
    start += 1
    for (let newline = pending.indexOf("\n", start); newline !== -1; newline = pending.indexOf("\n", start)) {
      const line = pending.slice(start, newline).trim()
      if (KEY_BODY.test(line) || KEY_HEADER.test(line)) {
        start = newline + 1
        continue
      }
      if (!SHORT_BODY.test(line)) return start
      const next = pending.indexOf("\n", newline + 1)
      if (next === -1) return undefined
      if (!KEY_END.test(pending.slice(newline + 1, next))) return start
      start = newline + 1
    }
    return undefined
  }

  // A cut in an over-long line that splits no secret: first after whitespace, then at spread points. Past the hard
  // limit the cut is made anyway, with the overlap kept back, so that memory stays bounded.
  const safeCut = (from: number) => {
    const whole = mask(pending)
    const splitsNothing = (at: number) => mask(pending.slice(0, at)) + mask(pending.slice(at)) === whole
    const last = pending.length - OVERLAP
    let tried = 0
    for (let at = last; at > from && tried < CUT_CANDIDATES; at--) {
      if (!/\s/.test(pending.charAt(at - 1))) continue
      tried++
      if (splitsNothing(at)) return at
    }
    for (let k = 0, at = last; k < SPREAD_CANDIDATES && at > from; k++, at -= SPREAD_STEP) {
      if (splitsNothing(at)) return at
    }
    return pending.length > 2 * HOLD ? Math.max(last, from) : from
  }

  // How far an unfinished line can be written: whole words, unless those words may be a secret.
  const wordsEnd = (from: number) => {
    const end = Math.max(pending.lastIndexOf(" "), pending.lastIndexOf("\t")) + 1
    if (holdWords || end <= from) return from
    const words = pending.slice(from, end)
    return Redact.mayHoldSecret(words) || SPANNING_SECRET.test(words) ? from : end
  }

  const drain = (last: boolean) => {
    dropKeyBody(last)
    if (insideKey) return ""
    let key = last ? undefined : openKey()
    let cut = last ? pending.length : Math.max(pending.lastIndexOf("\n"), pending.lastIndexOf("\r")) + 1
    // A block with no END line that is followed by a text line ends at that line; the piece then stops there, since
    // the masker would take everything after the BEGIN line for the block.
    let closed = false
    if (key !== undefined) {
      const over = blockEnd(key)
      if (over === undefined) {
        cut = Math.min(cut, pending.lastIndexOf("\n", key) + 1)
      } else {
        key = undefined
        cut = over
        closed = true
      }
    }
    if (!last && pending.length - cut > HOLD) {
      if (key !== undefined) {
        // Too long to hold: write the block up to its last complete line, and drop its body lines as they arrive.
        // The unfinished line stays, so that the body line it belongs to is still recognized as key material.
        const through = Math.max(pending.lastIndexOf("\n") + 1, key)
        insideKey = true
        const part = write(pending.slice(0, through))
        pending = pending.slice(through)
        return part
      }
      cut = safeCut(cut)
    }
    if (!last && key === undefined && !closed) cut = wordsEnd(cut)
    const part = pending.slice(0, cut)
    pending = pending.slice(cut)
    return part ? write(part) : ""
  }

  return {
    push: (text: string) => {
      pending += text
      return drain(false)
    },
    end: () => drain(true),
    changed: () => changed,
  }
}
