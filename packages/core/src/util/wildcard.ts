export * as Wildcard from "./wildcard.js"

/** Windows matches without case by default; `ignoreCase` overrides that per call (e.g. macOS file rules, or Linux sandboxes on Windows). */
export function match(input: string, pattern: string, ignoreCase = process.platform === "win32") {
  const text = fold(input.replaceAll("\\", "/"), ignoreCase)
  const glob = fold(pattern.replaceAll("\\", "/"), ignoreCase)
  if (matchGlob(text, glob)) return true
  // A trailing " *" also matches the command without its arguments.
  return glob.endsWith(" *") && matchGlob(text, glob.slice(0, -2))
}

function fold(value: string, ignoreCase: boolean) {
  return ignoreCase ? value.toLowerCase() : value
}

// Linear-time glob. A regex built from the pattern backtracks exponentially on long input that does not match, and
// patterns come from user config, so this only ever retreats to the last star.
function matchGlob(input: string, pattern: string) {
  let i = 0
  let p = 0
  let star = -1
  let mark = 0
  while (i < input.length) {
    if (p < pattern.length && pattern[p] === "*") {
      star = p++
      mark = i
    } else if (p < pattern.length && (pattern[p] === "?" || pattern[p] === input[i])) {
      p++
      i++
    } else if (star !== -1) {
      p = star + 1
      i = ++mark
    } else {
      return false
    }
  }
  while (pattern[p] === "*") p++
  return p === pattern.length
}
