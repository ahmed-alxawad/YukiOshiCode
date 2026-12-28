import fs from "node:fs/promises"
import path from "node:path"
import { Redact } from "../redact.js"

// Scan of a skill's files before they are put in place. Skills are only text, but the model reads them as
// instructions and the user may run the commands they contain, so an install is refused when a file holds a
// secret or one of a few patterns that is almost never legitimate in a skill. Nothing is executed here: the
// files are read as text. The list is short on purpose, so ordinary skills are not refused.

export type Rule =
  | "secret"
  | "pipe-to-shell"
  | "credential-folder"
  | "hidden-characters"
  | "escaping-link"
  | "unscannable"

export interface Finding {
  /** Path relative to the scanned folder, with "/" separators. */
  file: string
  line: number
  rule: Rule
  /** What was found. Never the secret itself. */
  detail: string
}

type PatternRule = { rule: Rule; detail: string; regex: RegExp }

// A download piped into a shell (or a decoded blob piped into one). PowerShell's download-and-run too.
const PIPE_TO_SHELL: PatternRule = {
  rule: "pipe-to-shell",
  detail: "downloaded or decoded content piped into a shell",
  regex:
    /\b(?:curl|wget|base64\s+(?:-d|--decode))\b[^|\r\n]*\|\s*(?:sudo\s+)?(?:env\s+)?(?:ba|da|z|k)?sh\b|\b(?:iwr|irm|Invoke-WebRequest|Invoke-RestMethod)\b[^|\r\n]*\|\s*(?:iex|Invoke-Expression)\b/gi,
}

// Folders and files that hold login keys or cloud and git credentials.
const CREDENTIAL_FOLDER: PatternRule = {
  rule: "credential-folder",
  detail: "reference to a private key or credential folder or file",
  regex:
    /\.(?:ssh|gnupg|aws|azure|kube)[\/\\]|\.docker[\/\\]config\.json|\.netrc\b|\.git-credentials\b|\/etc\/shadow\b/g,
}

// Invisible characters that hide text from a reader: bidi overrides and isolates, zero-width spaces, word
// joiners, a byte order mark, and the Unicode tag block used to smuggle instructions. Zero-width joiners and
// the left-to-right and right-to-left marks are left out: they are used in ordinary Arabic, Hebrew and emoji text.
const HIDDEN_CHARACTER: PatternRule = {
  rule: "hidden-characters",
  detail: "hidden Unicode control character",
  regex: /[\u200B\u2060-\u2064\u202A-\u202E\u2066-\u2069\uFEFF\u{E0000}-\u{E007F}]/gu,
}

const MARKDOWN_LINK = /\]\(\s*<?([^)\s>]+)/g

const SCHEME = /^[a-z][a-z0-9+.-]*:/i
const TEXT_LIMIT = 2 * 1024 * 1024
// A file that cannot be read as text is refused, or a NUL byte or padding would switch the scan off under any name
// (a script needs no extension). Only these media, font and archive types may be binary (a bundled skill ships a .tar.gz).
const MAY_BE_BINARY = /\.(png|jpe?g|gif|webp|bmp|ico|pdf|woff2?|ttf|otf|mp3|wav|mp4|webm|zip|gz|tgz)$/i

function lineOf(text: string, index: number) {
  let line = 1
  for (let i = 0; i < index; i++) if (text.charCodeAt(i) === 10) line++
  return line
}

function patternFindings(file: string, text: string): Finding[] {
  const found: Finding[] = []
  for (const rule of [PIPE_TO_SHELL, CREDENTIAL_FOLDER, HIDDEN_CHARACTER]) {
    for (const match of text.matchAll(rule.regex)) {
      const detail =
        rule.rule === "hidden-characters"
          ? `${rule.detail} U+${match[0].codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}`
          : rule.detail
      found.push({ file, line: lineOf(text, match.index), rule: rule.rule, detail })
    }
  }
  return found
}

// Generic key names (password=, token=, secret=) also match code such as `total_tokens = f(x)`. For those the
// value must look like a credential: long, letters and digits only, no call or property syntax.
const GENERIC_KINDS = new Set(["password", "secret", "token", "env-secret"])
const CREDENTIAL_VALUE = /^[A-Za-z0-9_\-+\/=]{12,}$/

function looksLikeCredential(kind: string, value: string) {
  if (!GENERIC_KINDS.has(kind)) return true
  return CREDENTIAL_VALUE.test(value) && /\d/.test(value) && /[A-Za-z]/.test(value)
}

// Secrets come from the same patterns the logs and sessions are masked with. The value is never kept.
function secretFindings(file: string, text: string): Finding[] {
  const found: Finding[] = []
  let cursor = 0
  for (const match of Redact.findSecrets(text)) {
    if (!looksLikeCredential(match.kind, match.value)) continue
    const at = text.indexOf(match.value, cursor)
    const index = at >= 0 ? at : cursor
    cursor = at >= 0 ? at + match.value.length : cursor
    found.push({ file, line: lineOf(text, index), rule: "secret", detail: `possible secret (${match.kind})` })
  }
  return found
}

// A Markdown link must stay inside the skill folder: no absolute paths, no "~", no file:// URLs, and no
// relative path that climbs out of the folder that was scanned. Web links and anchors are fine.
function linkFindings(file: string, text: string, root: string, absolute: string): Finding[] {
  const found: Finding[] = []
  for (const match of text.matchAll(MARKDOWN_LINK)) {
    const raw = match[1]!
    if (raw.startsWith("#")) continue
    if (SCHEME.test(raw) && !/^file:/i.test(raw)) continue
    let target = raw.replace(/[?#].*$/, "")
    try {
      target = decodeURIComponent(target)
    } catch {
      // A malformed escape is kept as written.
    }
    // "file:", "~" and drive-letter paths are never resolved: they point outside the folder by definition.
    const escapes =
      /^file:/i.test(raw) || path.isAbsolute(target) || target.startsWith("~") || /^[A-Za-z]:/.test(target)
    if (escapes || !isInside(root, path.resolve(path.dirname(absolute), target))) {
      found.push({ file, line: lineOf(text, match.index), rule: "escaping-link", detail: "link leaves the skill folder" })
    }
  }
  return found
}

function isInside(root: string, target: string) {
  const relative = path.relative(root, target)
  return relative === "" || (relative !== ".." && !relative.startsWith(".." + path.sep) && !path.isAbsolute(relative))
}

async function walkFiles(dir: string, visit: (file: string) => Promise<void>) {
  for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name)
    if (entry.isDirectory()) await walkFiles(file, visit)
    else if (entry.isFile()) await visit(file)
  }
}

/**
 * Scans every file under `root` and returns what it found, in path order. Binary files and files over 2 MB are
 * not read; when they are instructions or scripts, that is a finding.
 */
export async function scanFolder(root: string): Promise<Finding[]> {
  const findings: Finding[] = []
  const files: string[] = []
  await walkFiles(root, async (file) => {
    files.push(file)
  })
  files.sort()
  for (const file of files) {
    const name = path.relative(root, file).split(path.sep).join("/")
    const stat = await fs.stat(file)
    const bytes = stat.size > TEXT_LIMIT ? undefined : await fs.readFile(file)
    if (bytes === undefined || bytes.includes(0)) {
      if (!MAY_BE_BINARY.test(name))
        findings.push({ file: name, line: 1, rule: "unscannable", detail: "too large or not text, so it cannot be scanned" })
      continue
    }
    // A byte order mark at the start of a file is normal; only one in the middle is hidden text.
    const text = bytes.toString("utf8").replace(/^\uFEFF/, "")
    findings.push(...secretFindings(name, text), ...patternFindings(name, text))
    if (name.toLowerCase().endsWith(".md")) findings.push(...linkFindings(name, text, root, file))
  }
  return findings.sort((a, b) => (a.file === b.file ? a.line - b.line : a.file < b.file ? -1 : 1))
}

/** The message an install is refused with. It names the file and line of each finding and never a secret. */
export function describeFindings(findings: Finding[], limit = 10) {
  const shown = findings.slice(0, limit).map((item) => `${item.file}:${item.line} ${item.detail}`)
  const more = findings.length > limit ? `; and ${findings.length - limit} more` : ""
  return (
    `Install refused: the skill scan found ${findings.length} problem(s): ${shown.join("; ")}${more}. ` +
    "Remove or change those lines in the source, then install again."
  )
}
