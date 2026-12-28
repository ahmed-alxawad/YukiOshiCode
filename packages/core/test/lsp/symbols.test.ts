import { describe, expect, test } from "bun:test"
import { firstSymbolRange } from "../../src/lsp/symbols.js"

const at = (startLine: number, endLine: number) => ({
  range: { start: { line: startLine, character: 0 }, end: { line: endLine, character: 1 } },
})

describe("symbol lines for a #L attachment", () => {
  test("a line that starts a symbol selects the symbol, in 1-based lines", () => {
    // The class starts on 0-based line 2 (1-based: 3) and spans to 0-based 8; its method starts on 0-based 3.
    const symbols = [{ name: "Store", ...at(2, 8), children: [{ name: "load", ...at(3, 6) }] }]
    expect(firstSymbolRange(symbols, 3)).toEqual({ start: 3, end: 9 })
    expect(firstSymbolRange(symbols, 4)).toEqual({ start: 4, end: 7 })
  })

  test("SymbolInformation answers use their location", () => {
    const symbols = [{ name: "run", location: { uri: "file:///a.ts", ...at(9, 19) } }]
    expect(firstSymbolRange(symbols, 10)).toEqual({ start: 10, end: 20 })
  })

  test("a line that starts no symbol selects nothing", () => {
    expect(firstSymbolRange([{ name: "x", ...at(0, 0) }], 2)).toBeUndefined()
    expect(firstSymbolRange([{ name: "bad", range: { start: {}, end: {} } }], 1)).toBeUndefined()
    expect(firstSymbolRange([], 1)).toBeUndefined()
  })
})
