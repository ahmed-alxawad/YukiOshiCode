// Licence rules for THIRD-PARTY-NOTICES.md. An expression is accepted only when every licence it
// needs is on the allow list, so `MIT OR GPL-3.0` passes and `GPL-3.0 AND MIT` does not.

const ALLOWED = new Set([
  "0BSD",
  "Apache-2.0",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "BlueOak-1.0.0",
  "BSL-1.0",
  "CC0-1.0",
  "ISC",
  "MIT",
  "Unicode-3.0",
  "Unicode-DFS-2016",
  "Unlicense",
  "Zlib",
])

// Exceptions that only add permissions, and only with a licence that is allowed on its own.
const ALLOWED_EXCEPTIONS = new Set(["LLVM-exception"])

type Expression =
  | { kind: "license"; id: string; exception?: string }
  | { kind: "and" | "or"; left: Expression; right: Expression }

const TOKEN = /\s*(\(|\)|\/|[A-Za-z0-9.+-]+)/y

const tokenize = (text: string) => {
  const tokens: string[] = []
  let at = 0
  while (at < text.length) {
    if (text.slice(at).trim() === "") break
    TOKEN.lastIndex = at
    const match = TOKEN.exec(text)
    if (!match) throw new Error(`cannot read the licence expression "${text}" at position ${at}`)
    tokens.push(match[1]!)
    at = TOKEN.lastIndex
  }
  return tokens
}

export const parseLicense = (text: string): Expression => {
  const tokens = tokenize(text.trim())
  let next = 0
  const peek = () => tokens[next]
  const take = (expected?: string) => {
    const token = tokens[next++]
    if (token === undefined || (expected !== undefined && token !== expected)) {
      throw new Error(`cannot read the licence expression "${text}": expected ${expected ?? "a licence"}`)
    }
    return token
  }

  // Operators bind as in SPDX: WITH to one licence, AND tighter than OR. `/` is the old spelling of OR.
  const atom = (): Expression => {
    if (peek() === "(") {
      take("(")
      const inner = or()
      take(")")
      return inner
    }
    const id = take()
    if (!/^[A-Za-z0-9]/.test(id) || id === "AND" || id === "OR" || id === "WITH") {
      throw new Error(`cannot read the licence expression "${text}": unexpected "${id}"`)
    }
    if (peek() === "WITH") {
      take("WITH")
      return { kind: "license", id, exception: take() }
    }
    return { kind: "license", id }
  }
  const and = (): Expression => {
    let left = atom()
    while (peek() === "AND") {
      take("AND")
      left = { kind: "and", left, right: atom() }
    }
    return left
  }
  const or = (): Expression => {
    let left = and()
    while (peek() === "OR" || peek() === "/") {
      take(peek())
      left = { kind: "or", left, right: and() }
    }
    return left
  }

  const expression = or()
  if (next !== tokens.length) throw new Error(`cannot read the licence expression "${text}": extra "${tokens[next]}"`)
  return expression
}

const accepted = (expression: Expression): boolean => {
  if (expression.kind === "license") {
    if (!ALLOWED.has(expression.id)) return false
    return expression.exception === undefined || ALLOWED_EXCEPTIONS.has(expression.exception)
  }
  if (expression.kind === "and") return accepted(expression.left) && accepted(expression.right)
  return accepted(expression.left) || accepted(expression.right)
}

/** True when the expression is allowed. Throws when the text is not a readable expression. */
export const isAllowedLicense = (text: string) => accepted(parseLicense(text))

export const ALLOWED_LICENSES = [...ALLOWED].sort()
