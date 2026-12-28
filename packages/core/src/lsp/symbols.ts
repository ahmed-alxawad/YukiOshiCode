// The line range a `#L<n>` attachment selects when the line starts a symbol. Language servers count lines from 0 and
// the attachment counts them from 1, so the answer is converted to 1-based inclusive lines.

export interface LineRange {
  readonly start: number
  readonly end: number
}

/**
 * The 1-based lines of the first symbol that starts on `line` (1-based), searched depth-first through the symbols and
 * their children. Accepts both DocumentSymbol (`range`) and SymbolInformation (`location.range`) answers.
 */
export function firstSymbolRange(symbols: readonly unknown[], line: number): LineRange | undefined {
  for (const item of symbols) {
    if (!item || typeof item !== "object") continue
    const symbol = item as Record<string, unknown>
    const range = rangeOf(symbol)
    if (range && range.start === line - 1) return { start: range.start + 1, end: range.end + 1 }
    const nested = Array.isArray(symbol.children) ? firstSymbolRange(symbol.children, line) : undefined
    if (nested) return nested
  }
  return undefined
}

// The 0-based lines of a symbol's range, or undefined when the answer has no usable range.
function rangeOf(symbol: Record<string, unknown>): { readonly start: number; readonly end: number } | undefined {
  const location = symbol.location as { range?: unknown } | undefined
  const range = (symbol.range ?? location?.range) as
    | { start?: { line?: unknown }; end?: { line?: unknown } }
    | undefined
  const start = range?.start?.line
  const end = range?.end?.line
  if (typeof start !== "number" || typeof end !== "number") return undefined
  return { start, end }
}
