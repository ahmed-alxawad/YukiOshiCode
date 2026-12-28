// Adapted from YukiOshi Code, commit d8dbcdc2c6ed299074d1d71f8e70f91d53fe1ceb (MIT License), for OpenCode 2.6.7.
// Slug normalization follows Kilo Code's packages/kilo-memory (MIT License).
import { createHash } from "node:crypto"

export namespace MemorySlug {
  export const max = {
    key: 80,
    label: 96,
    hash: 10,
  }

  export function safe(input: string, opts: { max: number; fallback: string; lower?: boolean }) {
    const text = opts.lower ? input.toLowerCase() : input
    const value = text
      .normalize("NFKC")
      .replaceAll(/[^\p{L}\p{N}_.-]+/gu, "_")
      .replaceAll(/^_+|_+$/g, "")
      .slice(0, opts.max)
    return value || opts.fallback
  }

  export function hash(input: string, prefix: string) {
    return `${prefix}_${createHash("sha1").update(input).digest("hex").slice(0, max.hash)}`
  }
}
