export * as UnreadableCommand from "./unreadable-command.js"

import { ShellWords } from "../shell/words.js"

/** Set by the shell check when it cannot read all of what a command will run. */
export const METADATA_KEY = "unknown_script"

/** Such an ask needs a person: no rule, saved approval, mode or unattended runner may answer "allow". */
export function isUnreadableCommandAsk(metadata: Readonly<Record<string, unknown>> | undefined): boolean {
  return metadata?.[METADATA_KEY] === true
}

// Programs that run what they read, so a file or here-string on their input is code that the command line hides.
const RUNNER = /^(?:sh|bash|zsh|dash|ksh|python(?:\d+(?:\.\d+)?)?|perl|ruby|node|php|lua|source|\.)$/
const DOWNLOADER = new Set(["curl", "wget"])
const ASSIGNMENT = /^[A-Za-z_][A-Za-z0-9_]*=/
const URL_TEXT = /^[a-z][a-z0-9+.-]*:\/\//i
const ATTACHED_OUTPUT = /^-[A-Za-z]*o(.+)$/

function baseName(value: string): string {
  return (
    value
      .replace(/[?#].*$/, "")
      .replace(/\\/g, "/")
      .split("/")
      .pop()
      ?.toLowerCase() ?? ""
  )
}

/** The output file a download writes: `-o`/`--output` for curl, `-O`/`--output-document` for wget, a `>` redirect, or the remote name. */
function downloadedFiles(program: string, args: string[], redirects: ShellWords.Command["redirects"]): string[] {
  if (!DOWNLOADER.has(program)) return []
  const files = redirects.filter((redirect) => !redirect.input).map((redirect) => redirect.target.value)
  const url = args.find((arg) => URL_TEXT.test(arg))
  // curl's -o is the output and -O the remote name; wget's -O is the output and its -o is a log file.
  const outputFlag = program === "curl" ? /^-[A-Za-z]*o$/ : /^-[A-Za-z]*O$/
  const outputLong = program === "curl" ? "--output" : "--output-document"
  const remoteFlag = program === "curl" ? /^(?:-[A-Za-z]*O|--remote-name(?:-all)?)$/ : undefined
  let named = false
  let remote = false
  for (let index = 0; index < args.length; index++) {
    const arg = args[index]!
    if (outputFlag.test(arg) || arg === outputLong) {
      named = true
      if (index + 1 < args.length) files.push(args[++index]!)
    } else if (arg.startsWith(`${outputLong}=`)) {
      named = true
      files.push(arg.slice(outputLong.length + 1))
    } else if (program === "curl" && ATTACHED_OUTPUT.test(arg)) {
      // curl also takes the file joined to its flag: `-oa.sh`.
      named = true
      files.push(arg.replace(ATTACHED_OUTPUT, "$1"))
    } else if (remoteFlag?.test(arg)) {
      remote = true
    }
  }
  // wget saves under the URL's own name unless told otherwise; curl prints to stdout without -O.
  if (url && (remote || (program === "wget" && !named))) files.push(url)
  return files.filter((file) => file !== "-").map(baseName)
}

/**
 * True when a command line hides what it runs from the person reading it: a heredoc or here-string fed to an
 * interpreter, an ANSI-C `$'...'` word that names the program, or a file downloaded and then run in the same line.
 * These are asked about, never allowed; an ordinary `cat <<EOF > file` is not one of them.
 */
export function hiddenCommand(command: string): boolean {
  const parsed = ShellWords.parse(command, { home: "~", cwd: "." })
  const downloads: string[] = []
  for (const { words, redirects, stdin } of parsed) {
    const start = programIndex(words)
    if (start === words.length) continue
    const first = words[start]!
    if (first.source.startsWith("$'")) return true
    const program = baseName(first.value)
    const args = words.slice(start + 1).map((word) => word.value)
    if (stdin && RUNNER.test(program)) return true
    if (downloads.length && runsDownload(program, args, downloads)) return true
    downloads.push(...downloadedFiles(program, args, redirects))
  }
  return false
}

// Wrappers that run the command after them (`sudo bash x.sh`), and the counts or options they take before it.
const WRAPPER = /^(?:sudo|doas|env|nohup|timeout|nice|ionice|time|xargs|exec|command|stdbuf|setsid|unbuffer)$/
const COUNT = /^\d[\d.]*[smhd]?$/

/** The index of the program a simple command runs: past assignments, wrappers and what comes before the program. */
function programIndex(words: readonly ShellWords.Word[]): number {
  let index = 0
  while (index < words.length) {
    const value = words[index]!.value
    const skippable =
      ASSIGNMENT.test(value) || value.startsWith("-") || WRAPPER.test(baseName(value)) || COUNT.test(value)
    if (!skippable) break
    index++
  }
  return index
}

// A runner executes its first operand that is not an option (`bash -x x.sh` runs x.sh). Later operands are its
// arguments, so `python3 parse.py data.json` reads data.json and does not run it.
function runsDownload(program: string, args: string[], downloads: string[]): boolean {
  if (downloads.includes(program)) return true
  const script = args.find((arg) => !arg.startsWith("-"))
  return RUNNER.test(program) && script !== undefined && downloads.includes(baseName(script))
}
