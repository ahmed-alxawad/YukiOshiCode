import { describe, expect, test } from "bun:test"
import { go, logoArt, renderArt, renderCode, renderWordmark } from "../src/logo"

const visible = (line: string) => line.replace(/\x1b\[[0-9;]*m/g, "")

describe("logo", () => {
  test("every traced line has one part code per character", () => {
    for (const variant of [logoArt.dark, logoArt.light]) {
      for (const art of [variant.wordmark, variant.emblemLarge, variant.emblemMedium]) {
        expect(art.lines.length).toBeGreaterThan(0)
      }
      for (const [row, line] of variant.wordmark.lines.entries()) {
        expect(variant.wordmark.parts[row]?.length ?? 0).toBe(Array.from(line).length)
      }
    }
  })

  test("plain wordmark keeps its shape without colour codes", () => {
    const plain = renderWordmark({ pad: "  " })
    expect(plain.at(-1)).toContain("C O D E")
    expect(plain.every((line) => !line.includes("\x1b["))).toBe(true)
    const coloured = renderArt(logoArt.dark.wordmark, { color: true, variant: logoArt.dark })
    expect(coloured.map(visible)).toEqual(renderArt(logoArt.dark.wordmark))
  })

  test("code line is centred under the wordmark", () => {
    const code = renderCode()
    expect(code.trim()).toBe("< /  C O D E  >")
    expect(code.startsWith(" ")).toBe(true)
  })

  test("go mark is still exported for the upsell and splash", () => {
    expect(go.left.length).toBe(go.right.length)
  })
})
