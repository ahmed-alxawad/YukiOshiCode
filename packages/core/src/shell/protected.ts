export * as ShellProtected from "./protected.js"

import { Effect, Option } from "effect"
import { readlinkSync, realpathSync, statSync } from "node:fs"
import { readdir } from "node:fs/promises"
import path from "path"
import { Global } from "@yukioshi/util/global"
import type { FileAccess } from "../file-access.js"
import { SafetyGuards } from "../permission/guards.js"
import { ShellScan } from "./scan.js"
import { ShellSelect } from "./select.js"
import { ShellWords } from "./words.js"
import { ShellWrappers } from "./wrappers.js"

// The shell tool's version of the protected paths the file tools refuse: what a command reads, writes, searches or
// hands to another shell is judged before it runs. Script files are not read; the sandbox is the barrier for those.

export type Inspection = {
  /** Why the command must not run at all. */
  refusal?: string
  /** Part of what would run cannot be read from the command, so a person has to decide. */
  unreadable: boolean
  /** The same commands without wrappers and those handed to another shell, so that deny rules meet them. */
  plain: string[]
  /** Files outside the project that file commands name. */
  external: FileAccess.Target[]
}

type Analysis = {
  reads: Set<string>
  writes: Set<string>
  /** Every file named by a file command or a redirect, to see where its links land. */
  targets: Set<string>
  /** Operands of file commands, which ask before leaving the project. */
  files: Set<string>
  trees: Set<string>
  plain: Set<string>
  unreadable: boolean
}

const CWD = new Set(["cd", "chdir", "popd", "pushd", "push-location", "set-location"])
const FILES = new Set([
  ...CWD,
  ..."rm cp mv mkdir touch chmod chown tee cat get-content set-content add-content".split(" "),
  ..."copy-item move-item remove-item new-item rename-item".split(" "),
])
// File commands above that only read or change directory.
const READS = new Set([...CWD, "cat", "get-content", "dir", "type"])
// Commands that show or pack what is in the files they are given.
const CONTENT_READERS = new Set(
  (
    "cat tac nl head tail less more grep egrep fgrep rg sed awk base64 xxd od hexdump strings sort uniq cut " +
    "diff cmp tar zip cp get-content type"
  ).split(" "),
)
// Readers whose first operand is a pattern or program, not a file, unless it is given with -e or -f.
const PATTERN_FIRST = new Set(["grep", "egrep", "fgrep", "rg", "sed", "awk"])
// Their options that take the next word as a value, which is then not a file either.
const PATTERN_OPTIONS_WITH_VALUE = /^-(?:[ABCmefdDgt]|-regexp|-file|-max-count|-context|-glob|-type)$/
// In awk these take a value too; in grep and rg -v and -F are plain switches.
const AWK_OPTIONS_WITH_VALUE = /^-[vF]$/
// Options whose value names a file the tool reads, for the tools that take them.
const FILE_FLAGS = new Set(["-f", "--file"])
const FILE_OPTIONS = new Map<string, ReadonlySet<string>>([
  ...[...PATTERN_FIRST].map((name): [string, ReadonlySet<string>] => [name, FILE_FLAGS]),
  ["diff", new Set(["-X", "--exclude-from", "--from-file", "--to-file"])],
  ["tar", new Set(["-T", "--files-from", "-X", "--exclude-from"])],
  ["rsync", new Set(["--files-from", "--exclude-from", "--include-from"])],
  [
    "curl",
    new Set("-d --data --data-ascii --data-binary --data-urlencode -F --form -K --config -T --upload-file".split(" ")),
  ],
])
// Tools that walk into the folders they are given: grep and friends only with a recursive flag.
const GREP = new Set(["grep", "egrep", "fgrep"])
const COPIES = new Set(["cp", "scp", "rsync", "zip"])
const SHELLS = new Set(["sh", "bash", "zsh", "dash", "ksh", "fish"])
const KEYWORDS = new Set(["if", "then", "elif", "else", "while", "until", "do", "coproc", "!", "{", "}"])
// PowerShell commands that run text they are given, whose text is not read.
const PS_NESTED = new Set(["invoke-expression", "iex", "invoke-command", "icm", "powershell", "pwsh"])
const GIT_OPTIONS_WITH_VALUE = new Set(["-C", "-c", "--git-dir", "--work-tree", "--namespace"])
// How many shells inside one another are read before a person is asked.
const MAX_NESTING = 3

/** The file operands of a command that shows file contents. */
function readArgs(name: string, args: string[]) {
  const out: string[] = []
  let pattern = PATTERN_FIRST.has(name)
  let value = false
  for (const arg of args) {
    if (value) {
      value = false
      continue
    }
    if (arg.startsWith("-")) {
      if (PATTERN_FIRST.has(name) && PATTERN_OPTIONS_WITH_VALUE.test(arg)) value = true
      if (name === "awk" && AWK_OPTIONS_WITH_VALUE.test(arg)) value = true
      if (/^-(?:[ef]|-(?:regexp|file)(?:=|$))/.test(arg)) pattern = false
      continue
    }
    if (pattern) {
      pattern = false
      continue
    }
    out.push(arg)
  }
  // The last operand of cp is where it writes.
  return name === "cp" ? out.slice(0, -1) : out
}

/** The file named by an option of a file-reading tool, or undefined when the value is not a file. */
function fileOperand(tool: string, name: string, value: string) {
  if (tool !== "curl") return value
  if (name === "-K" || name === "--config") return value
  if (name === "-T" || name === "--upload-file") return value === "-" ? undefined : value
  if (name === "-F" || name === "--form") return value.match(/=@([^;]+)/)?.[1]
  if (name === "--data-urlencode") return value.match(/^[^=@]*@(.+)$/)?.[1]
  return value.startsWith("@") && value !== "@-" ? value.slice(1) : undefined
}

/** The option a word is, when it is one of the names, with the value it carries in the same word. */
function fileOption(word: string, names: ReadonlySet<string>): { name: string; value?: string } | undefined {
  if (word.startsWith("--")) {
    const eq = word.indexOf("=")
    const name = eq === -1 ? word : word.slice(0, eq)
    if (!names.has(name)) return undefined
    return { name, value: eq === -1 ? undefined : word.slice(eq + 1) }
  }
  if (!word.startsWith("-")) return undefined
  // A short option can sit in a cluster (`-rf FILE`); its value is the rest of the word, or the next word.
  for (let at = 1; at < word.length; at++) {
    const name = `-${word[at]}`
    if (names.has(name)) return { name, value: word.slice(at + 1) || undefined }
  }
  return undefined
}

/** The files that options of a file-reading tool name, such as `grep -f KEYS` or `curl -d @body`. */
function fileOptionReads(tool: string, args: string[]) {
  const names = FILE_OPTIONS.get(tool)
  if (!names) return []
  const out: string[] = []
  for (let at = 0; at < args.length; at++) {
    const option = fileOption(args[at]!, names)
    if (!option) continue
    const value = option.value ?? args[++at]
    const file = value === undefined ? undefined : fileOperand(tool, option.name, value)
    if (file) out.push(file)
  }
  return out
}

/** The folders a command searches or copies through: nothing unless it recurses into them. */
function treeArgs(name: string, args: string[]) {
  if (name === "find") return findRoots(args)
  if (name === "tar") return readArgs(name, args)
  const recursive =
    name === "rg" ||
    (GREP.has(name) &&
      args.some((arg) => /^-[a-zA-Z]*[rR]/.test(arg) || /^--(dereference-)?recursive$/.test(arg))) ||
    (COPIES.has(name) && args.some((arg) => /^-[a-zA-Z]*[raR]/.test(arg) || /^--(recursive|archive)$/.test(arg)))
  if (!recursive) return []
  const roots = readArgs(name, args)
  // Without a folder, grep and rg search the current one.
  return roots.length || !(GREP.has(name) || name === "rg") ? roots : ["."]
}

// `find` takes its folders before its expressions; with none, it searches the current folder.
function findRoots(args: string[]) {
  const roots: string[] = []
  let at = 0
  while (at < args.length && /^(-[HLP]|-O\d*|-D)$/.test(args[at]!)) at += args[at] === "-D" ? 2 : 1
  for (; at < args.length && !/^[-(!)]/.test(args[at]!); at++) roots.push(args[at]!)
  return roots.length ? roots : ["."]
}

/** A word as a path: the part before a wildcard, or nothing when it is only known while running. */
function spelled(word: string) {
  const wildcard = /[?*[]/.exec(word)
  if (wildcard?.index === 0 || word.includes("$") || word.includes("`") || word.startsWith("(")) return
  return (wildcard ? word.slice(0, wildcard.index) : word) || undefined
}

function add(sets: Set<string>[], words: string[]) {
  for (const word of words) {
    const file = spelled(word)
    if (file) for (const set of sets) set.add(file)
  }
}

/** Words whose text is run as a command line, or the shell's options before its script. */
function nested(
  program: string,
  args: ShellWords.Word[],
  stdin: boolean,
): { scripts: string[]; unknown: boolean } {
  const script = (words: ShellWords.Word[]) => ({
    scripts: words.length ? [words.map((word) => word.value).join(" ")] : [],
    unknown: !words.length || words.some((word) => !word.known),
  })
  const processOutput = (word: ShellWords.Word | undefined) => word?.source.startsWith("<(") ?? false
  const none = { scripts: [], unknown: false }
  if (program === "eval") return args.length ? script(args) : none
  if (program === "su") {
    const flag = args.findIndex((word) => word.value === "-c" || word.value === "--command")
    return flag === -1 ? none : script(args.slice(flag + 1, flag + 2))
  }
  if (program === "source" || program === ".") return { scripts: [], unknown: processOutput(args[0]) }
  if (program === "find") {
    const lines = args.flatMap((word, index) => {
      if (!/^-(?:exec|execdir|ok|okdir)$/.test(word.value)) return []
      const end = args.findIndex((next, at) => at > index && (next.value === ";" || next.value === "+"))
      const words = args.slice(index + 1, end === -1 ? undefined : end)
      return words.length ? [words.map((item) => item.source).join(" ")] : []
    })
    return { scripts: lines, unknown: false }
  }
  if (!SHELLS.has(program)) return none
  // A shell takes its options first; what follows is the script for `-c`, else a script file.
  let at = 0
  let takesScript = false
  let readsStdin = false
  while (/^[-+]./.test(args[at]?.value ?? "")) {
    const option = args[at]!.value
    if (option === "--") {
      at++
      break
    }
    if (/^-[a-zA-Z]*c/.test(option)) takesScript = true
    if (/^-[a-zA-Z]*s/.test(option)) readsStdin = true
    at += /^(?:[-+][a-zA-Z]*[oO]|--rcfile|--init-file)$/.test(option) ? 2 : 1
  }
  if (takesScript) {
    // `bash -c -- 'text'` passes the script after the end-of-options marker.
    if (args[at]?.value === "--") at++
    return script(args.slice(at, at + 1))
  }
  // Without a script file, or with -s, the shell runs whatever arrives on its input.
  return { scripts: [], unknown: ((readsStdin || !args[at]) && stdin) || processOutput(args[at]) }
}

function posix(text: string, variables: ShellWords.Variables, result: Analysis, depth: number) {
  for (const command of ShellWords.parse(text, variables)) {
    for (const redirect of command.redirects) {
      const file = redirect.target.value
      add(redirect.input ? [result.reads, result.targets] : [result.writes, result.targets], [file])
    }
    // `function name { command` puts the body's first command behind the name.
    const body = command.words[0]?.value === "function" ? 2 : 0
    const start = command.words.findIndex((word, at) => at >= body && !KEYWORDS.has(word.value))
    if (start === -1) continue
    const words = command.words.slice(start)
    const values = words.map((word) => word.value)
    const { index, unclear } = ShellWrappers.wrappedProgram(values)
    if (unclear) result.unreadable = true
    const written = values[index]
    if (written === undefined) continue
    if (!words[index]!.known) result.unreadable = true
    const name = written.replace(/^\\/, "").replace(/^.*\//, "")
    const args = values.slice(index + 1)

    let rest = args
    if (name === "git") {
      let at = 0
      while (args[at]?.startsWith("-")) at += GIT_OPTIONS_WITH_VALUE.has(args[at]!) ? 2 : 1
      rest = args.slice(at)
    }
    if (depth > 0 || index > 0 || name !== written || rest.length !== args.length)
      result.plain.add([name, ...rest].join(" "))

    add([result.reads, result.targets], fileOptionReads(name, args))
    add([result.trees], treeArgs(name, args))
    if (CONTENT_READERS.has(name)) add([result.reads, result.targets], readArgs(name, args))
    if (FILES.has(name)) {
      const operands = args.filter((arg) => !arg.startsWith("-") && !(name === "chmod" && arg.startsWith("+")))
      // Files named after `cd` are resolved from the old folder, so the new one is checked itself.
      add(CWD.has(name) ? [result.reads, result.targets] : [result.targets], operands)
      if (!CWD.has(name)) add([result.files], operands)
      if (!READS.has(name)) add([result.writes], operands)
    }

    const inner = nested(name, words.slice(index + 1), command.stdin)
    if (inner.unknown || (depth >= MAX_NESTING && inner.scripts.length)) result.unreadable = true
    if (depth < MAX_NESTING) for (const script of inner.scripts) posix(script, variables, result, depth + 1)
  }
}

// PowerShell redirects are not read, as before.
function powershell(text: string, variables: ShellWords.Variables, result: Analysis) {
  const scanned = ShellScan.scanPowerShell(text)
  if (scanned.kind === "opaque") return
  for (const command of scanned.commands) {
    const [first, ...args] = command.words.map((word) =>
      word
        .replace(/^(["'])(.*)\1$/s, "$2")
        .replace(/\$(?:env:)?HOME(?![A-Za-z0-9_])/gi, () => variables.home)
        .replace(/\$PWD(?![A-Za-z0-9_])/gi, () => variables.cwd),
    )
    const name = first?.toLowerCase() ?? ""
    if (PS_NESTED.has(name)) result.unreadable = true
    const operands = args.filter((arg) => !arg.startsWith("-"))
    if (CONTENT_READERS.has(name)) add([result.reads, result.targets], operands)
    if (FILES.has(name)) {
      add(CWD.has(name) ? [result.reads, result.targets] : [result.targets, result.files], operands)
      if (!READS.has(name)) add([result.writes], operands)
    }
  }
}

export function analyze(command: string, shell: string, variables: ShellWords.Variables): Analysis {
  const result: Analysis = {
    reads: new Set(),
    writes: new Set(),
    targets: new Set(),
    files: new Set(),
    trees: new Set(),
    plain: new Set(),
    unreadable: false,
  }
  if (ShellSelect.ps(shell)) powershell(command, variables, result)
  else posix(command, variables, result, 0)
  return result
}

// As many links as the kernel follows before it gives up.
const MAX_LINK_HOPS = 40

/**
 * Real path of the deepest existing ancestor, with the missing tail re-attached. A link whose target does
 * not exist yet is followed too, since writing through it creates the target. Undefined for a link loop.
 */
function realTarget(target: string, hops = 0): string | undefined {
  if (hops > MAX_LINK_HOPS) return
  const missing: string[] = []
  let current = path.resolve(target)
  for (;;) {
    try {
      return path.join(realpathSync.native(current), ...missing.reverse())
    } catch {
      const parent = path.dirname(current)
      if (parent === current) return path.resolve(target)
      let link: string | undefined
      try {
        link = readlinkSync(current)
      } catch {
        link = undefined
      }
      if (link !== undefined) {
        const from = realTarget(parent, hops + 1)
        if (from === undefined) return
        return realTarget(path.join(path.resolve(from, link), ...missing.reverse()), hops + 1)
      }
      missing.push(path.basename(current))
      current = parent
    }
  }
}

const inside = (root: string, child: string) => {
  const relative = path.relative(root, child)
  return relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative)
}

/** Judged relative to the project when inside it, so that the folders above a project do not count. */
function refusalFor(file: string, root: string) {
  return SafetyGuards.check("read", [inside(root, file) ? path.relative(root, file) : file])?.reason
}

/** Why a path may not be touched because of where its links land. The path as spelled is checked elsewhere. */
function linkRefusal(file: string, root: string) {
  const real = realTarget(file)
  if (real === undefined) return `refusing to follow a link loop: ${file}`
  if (real === path.resolve(file)) return
  return refusalFor(real, realTarget(root) ?? root)
}

// Entries looked at below one folder before the check gives up. A large checkout with its dependencies is
// about 90 thousand entries; past 300 thousand a person is asked instead.
const WALK_LIMIT = 300_000
// Every checkout has a repository folder, and its files are refused by name when a command reads them directly.
// Searching it would ask about every `grep -r` in a repository. Installed packages are public, some of them bring
// an example `.env`, and they are most of the entries of a checkout.
const SKIPPED = new Set([".git", "node_modules"])

/**
 * Looks breadth first through a folder for a path the file tools refuse, so that `grep -r` or `find -exec` cannot
 * read what a direct read would not. Links are not followed. Many projects hold a `.env`, so it only makes the
 * command unreadable: a person is asked, instead of refusing every search in such a project.
 */
export async function protectedBelow(folder: string, root: string, limit = WALK_LIMIT) {
  const queue = [folder]
  let seen = 0
  let unreadable = false
  for (let at = 0; at < queue.length; at++) {
    // A folder that cannot be listed holds nothing a command can read through it.
    const entries = await readdir(queue[at]!, { withFileTypes: true }).catch(() => [])
    for (const entry of entries) {
      if (SKIPPED.has(entry.name.toLowerCase())) continue
      if (++seen > limit) return { unreadable: true, refusal: undefined }
      const full = path.join(queue[at]!, entry.name)
      const refusal = refusalFor(full, root)
      if (refusal && /^\.env(?:\..+)?$/.test(entry.name.toLowerCase())) unreadable = true
      else if (refusal) return { unreadable, refusal }
      if (entry.isDirectory()) queue.push(full)
    }
  }
  return { unreadable, refusal: undefined }
}

const isDirectory = (file: string) => {
  try {
    return statSync(file).isDirectory()
  } catch {
    return false
  }
}

export const inspect = Effect.fnUntraced(function* (
  access: FileAccess.Interface,
  input: { readonly command: string; readonly program: string; readonly target: FileAccess.Target },
) {
  // Links and folders can only be looked at on this computer.
  const local = input.target.environment.local
  const found = analyze(input.command, input.program, {
    home: local ? Global.Path.home : "~",
    cwd: input.target.absolute,
  })
  const output: Inspection = { unreadable: found.unreadable, plain: [...found.plain], external: [] }
  // `unchecked`, so that a refused lookup does not read as "no file" and the target of a write is still known.
  const resolve = (file: string, kind?: FileAccess.Kind) =>
    access.resolve({ path: file, base: input.target, kind, unchecked: true }).pipe(Effect.option)
  // Why the file tools would refuse this path. They judge it by the project, so `config` stays `.git/config` after
  // `cd .git`, and before they look at it, so that a file that cannot be looked at is refused all the same.
  const refusedByTools = (file: string) =>
    access.resolve({ path: file, base: input.target, kind: "file" }).pipe(
      Effect.as(undefined),
      Effect.catch((error) =>
        Effect.succeed(
          error.cause instanceof Error && error.cause.message.startsWith("refusing")
            ? error.cause.message
            : undefined,
        ),
      ),
    )
  // The folder of the session, which links are judged against.
  const root = (yield* access.resolve({ path: ".", kind: "directory", unchecked: true })).absolute

  for (const file of new Set([...found.reads, ...found.writes, ...found.targets])) {
    const target = Option.getOrUndefined(yield* resolve(file))
    // A file a command only writes is refused outside the project, like the shell profile.
    const judged =
      !target || found.reads.has(file) || (found.writes.has(file) && target.externalDirectory !== undefined)
    if (judged) output.refusal ??= yield* refusedByTools(file)
    if (!target) {
      // Where it leads is not known, so a person decides.
      output.unreadable = true
      continue
    }
    output.refusal ??=
      (judged ? SafetyGuards.check("read", [target.resource])?.reason : undefined) ??
      (local ? linkRefusal(target.absolute, root) : undefined)
    if (!found.files.has(file) || !target.externalDirectory) continue
    const external =
      local && isDirectory(target.absolute)
        ? Option.getOrUndefined(yield* resolve(file, "directory"))
        : target
    if (external) output.external.push(external)
  }

  // A folder that is searched or copied is looked into, so that a protected file below it is not read by accident.
  if (found.trees.size && !local) output.unreadable = true
  for (const tree of local ? found.trees : []) {
    if (output.refusal) break
    output.refusal = yield* refusedByTools(tree)
    if (output.refusal) break
    const target = Option.getOrUndefined(yield* resolve(tree, "directory"))
    if (!target) {
      output.unreadable = true
      continue
    }
    output.refusal =
      SafetyGuards.check("read", [target.resource])?.reason ?? linkRefusal(target.absolute, root)
    if (output.refusal) break
    // A folder reached through a link is judged by the names it really has.
    const walk = yield* Effect.promise(() =>
      protectedBelow(realTarget(target.absolute) ?? target.absolute, realTarget(root) ?? root),
    )
    output.refusal = walk.refusal
    if (walk.unreadable) output.unreadable = true
  }
  return output
})
