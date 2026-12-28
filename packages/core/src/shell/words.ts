export * as ShellWords from "./words.js"

// A small reader of command text for the protected path check. Unlike ShellScan it never gives up: it reports the
// words, redirects and substitutions it can see, also in commands the scanner calls opaque, and marks what is only
// known while the command runs.

export type Word = {
  /** The word without quotes, with $HOME and $PWD filled in. */
  readonly value: string
  /** False when the shell fills part of the word in only while running. */
  readonly known: boolean
  readonly source: string
}

export type Command = {
  readonly words: Word[]
  readonly redirects: { readonly input: boolean; readonly target: Word }[]
  /** Something arrives on the command's input. */
  stdin: boolean
}

export type Variables = { readonly home: string; readonly cwd: string }

const ESCAPES: Record<string, string> = { n: "\n", t: "\t", r: "\r", "\\": "\\", "'": "'", '"': '"' }

export function parse(source: string, variables: Variables): Command[] {
  const commands: Command[] = []
  list(0, undefined)
  return commands

  /** Reads commands until `end`, and returns the position after it. */
  function list(start: number, end: ")" | "`" | undefined): number {
    let at = start
    let command: Command = { words: [], redirects: [], stdin: false }
    let redirect: { input: boolean } | "heredoc" | "tabs-heredoc" | "herestring" | undefined
    const heredocs: { delimiter: string; quoted: boolean; tabs: boolean }[] = []

    const finish = (piped: boolean) => {
      if (command.words.length || command.redirects.length) commands.push(command)
      command = { words: [], redirects: [], stdin: piped }
      redirect = undefined
    }

    while (at < source.length) {
      const char = source[at]!
      if (char === end) {
        finish(false)
        return at + 1
      }
      if (char === " " || char === "\t" || char === "\r") {
        at++
        continue
      }
      if (char === "\\" && source[at + 1] === "\n") {
        at += 2
        continue
      }
      if (char === "#") {
        while (at < source.length && source[at] !== "\n") at++
        continue
      }
      if (char === "\n") {
        finish(false)
        at++
        for (const heredoc of heredocs.splice(0)) at = body(at, heredoc)
        continue
      }
      const process = (char === "<" || char === ">") && source[at + 1] === "("
      if (!process) {
        const operator = /^(?:&>>?|\d*(?:<<<|<<-|<<|<>|<&|>&|>>|>\||>|<))/.exec(source.slice(at))?.[0]
        if (operator) {
          at += operator.length
          const kind = operator.replace(/^\d+/, "")
          if (kind === "<<<" || kind.startsWith("<<")) command.stdin = true
          if (kind === "<<<") redirect = "herestring"
          else if (kind === "<<") redirect = "heredoc"
          else if (kind === "<<-") redirect = "tabs-heredoc"
          else {
            const input = kind.startsWith("<")
            if (input) command.stdin = true
            redirect = { input }
          }
          continue
        }
        if (char === ";" || char === "&" || char === "|" || char === "(" || char === ")") {
          const pipe = char === "|" && source[at + 1] !== "|"
          finish(pipe)
          at += source[at + 1] === char || (pipe && source[at + 1] === "&") ? 2 : 1
          continue
        }
      }
      const { word, next, quoted } = read(at)
      at = next
      if (redirect === "heredoc" || redirect === "tabs-heredoc")
        heredocs.push({ delimiter: word.value, quoted, tabs: redirect === "tabs-heredoc" })
      else if (redirect === "herestring") {
        // A here-string is text, not a file.
      } else if (redirect) {
        // `2>&1` and `<&-` move descriptors.
        if (!/^(?:\d+|-)$/.test(word.source)) command.redirects.push({ input: redirect.input, target: word })
      } else command.words.push(word)
      redirect = undefined
    }
    finish(false)
    return at
  }

  function body(start: number, heredoc: { delimiter: string; quoted: boolean; tabs: boolean }) {
    let at = start
    while (at < source.length) {
      const newline = source.indexOf("\n", at)
      const stop = newline === -1 ? source.length : newline
      const line = source.slice(at, stop)
      if ((heredoc.tabs ? line.replace(/^\t+/, "") : line) === heredoc.delimiter) return stop + 1
      // An unquoted body still runs its substitutions.
      if (!heredoc.quoted)
        for (const match of line.matchAll(/\$\(([^()]*)\)|`([^`]*)`/g))
          commands.push(...parse(match[1] ?? match[2]!, variables))
      at = stop + 1
    }
    return at
  }

  function read(start: number) {
    let at = start
    let value = ""
    let known = true
    let quoted = false
    let double = false
    while (at < source.length) {
      const char = source[at]!
      if (!double && (char === "<" || char === ">") && source[at + 1] === "(") {
        const next = list(at + 2, ")")
        value += source.slice(at, next)
        known = false
        at = next
        continue
      }
      if (!double && /[\s;&|<>()]/.test(char)) break
      if (char === "\\") {
        const next = source[at + 1] ?? ""
        quoted = true
        if (next !== "\n") value += double && !'$`"\\'.includes(next) ? `\\${next}` : next
        at += 2
        continue
      }
      if (char === '"') {
        double = !double
        quoted = true
        at++
        continue
      }
      if (!double && char === "'") {
        const close = source.indexOf("'", at + 1)
        value += source.slice(at + 1, close === -1 ? undefined : close)
        quoted = true
        at = close === -1 ? source.length : close + 1
        continue
      }
      if (!double && char === "$" && source[at + 1] === "'") {
        quoted = true
        for (at += 2; at < source.length && source[at] !== "'"; at++) {
          if (source[at] !== "\\") {
            value += source[at]
            continue
          }
          const code = /^\\(?:x([\da-fA-F]{1,2})|([0-7]{1,3}))/.exec(source.slice(at))
          if (code) {
            value += String.fromCharCode(parseInt(code[1] ?? code[2]!, code[1] ? 16 : 8))
            at += code[0].length - 1
            continue
          }
          at++
          value += ESCAPES[source[at]!] ?? `\\${source[at]}`
        }
        at++
        continue
      }
      if (char === "`") {
        const next = list(at + 1, "`")
        value += source.slice(at, next)
        known = false
        at = next
        continue
      }
      if (char === "$" && source[at + 1] === "(") {
        const next = list(at + 2, ")")
        value += source.slice(at, next)
        known = false
        at = next
        continue
      }
      if (char === "$") {
        const variable = /^\$(?:\{(HOME|PWD)\}|(HOME|PWD)(?![A-Za-z0-9_]))/.exec(source.slice(at))
        if (variable) {
          value += (variable[1] ?? variable[2]) === "HOME" ? variables.home : variables.cwd
          at += variable[0].length
          continue
        }
        if (/[A-Za-z_0-9@*#?!{-]/.test(source[at + 1] ?? "")) known = false
      }
      value += char
      at++
    }
    // A stray character the loop cannot take still has to be passed.
    if (at === start) at++
    return { word: { value, known, source: source.slice(start, at) }, next: at, quoted }
  }
}
