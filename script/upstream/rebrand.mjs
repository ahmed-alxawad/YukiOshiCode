#!/usr/bin/env node
// Deterministic rebrand of an upstream OpenCode source tree to YukiOshi naming.
//
//   node rebrand.mjs <source-tree> <empty-destination> [--report <file.json>]
//
// Every decision is made from the matched word, the text around it on the same line, and the file
// extension. Paths are never consulted, because v2 moved code between packages and the same line
// must be renamed the same way in the merge base and in the merge target.
//
// Bytes are preserved: files are handled as latin1, binary files are copied, exec bits and symlinks
// are recreated. Running the script on its own output changes nothing.
import fs from "node:fs"
import path from "node:path"
import { pathToFileURL } from "node:url"

const REPO = "ahmed-alxawad/YukiOshiCode"
const REPO_URL = `https://github.com/${REPO}`

// Registry packages published by upstream. The fork consumes the published name, so it must stay.
const EXTERNAL_SCOPED = /^\/pty(?![A-Za-z0-9_])/

// Headers that identify the client to OpenCode's own hosted services (Zen, Go, Console).
// The fork renamed them in the snapshot and restored them in fc8c6d101a; other x-opencode-* headers
// belong to the local server protocol and are renamed.
const SERVICE_HEADER = /^-(?:session-id|parent-session-id|session|request|client|project|org-id)(?![A-Za-z-])/

// Upstream products and assets that keep their name.
const PRODUCT = /^ (?:Zen|Go|Console|Black|Sans|Mono|DS|Enterprise|Stats)\b/

const CLI_WORD =
  /^ (?:--?[a-z]|(?:acp|agent|api|attach|auth|automation|completion|db|debug|export|generate|github|import|login|logout|mcp|migrate|mini|models?|plug|plugin|pr|providers?|run|serve|service|session|sessions|skill|stats|tui|uninstall|update|upgrade|web|x)(?![A-Za-z]))/

const IDENT = /[A-Za-z0-9_$]/
const PROSE_EXT = new Set([".md", ".mdx", ".txt"])

function lower(pre, post, line, ext) {
  const prev = pre.slice(-1)
  const next = post[0] ?? ""
  const prose = PROSE_EXT.has(ext)
  const comment = /^\s*(?:\/\/|\*|\/\*|#|\{\/\*)/.test(line)

  // npm scopes. v1 used @opencode-ai/*, v2 uses @opencode/*; both are the fork's @yukioshi/*.
  if (prev === "@") {
    if (/^-ai(?![A-Za-z0-9_-])/.test(post)) return ["yukioshi", 3]
    if (EXTERNAL_SCOPED.test(post)) return null
    // Also the scope alone in a path list or written inside a regular expression. Not e-mail like domains.
    if (/^(?:\(\?:-ai\)\?)\\\//.test(post)) return ["yukioshi", "(?:-ai)?".length]
    return /^(?:\/|\\\/|\[|["'`])/.test(post) ? "yukioshi" : null
  }

  // HTTP headers.
  if (/x-$/i.test(pre) && next === "-") return SERVICE_HEADER.test(post) ? null : "yukioshi"

  // Repository names that REPOSITORY did not rewrite (issue links, the pre-rename organisation).
  if (/(?:anomalyco|sst)[/:]$/.test(pre) || next === "#") return null

  // Hosted domains. Rewritten ones are listed in URLS; the rest are services the fork does not run.
  if (/^\.(?:ai|com|dev|sh|test)(?![A-Za-z0-9-])/.test(post)) return null
  if (/^\.example(?![A-Za-z0-9-])/.test(post)) return "yukioshi"

  // The packages/opencode folder kept its name in the fork.
  if (/(?:packages\/|\.\.\/)$/.test(pre) && !IDENT.test(next)) return null

  // The program name between two terminal colour codes of a template.
  if (/\$\{bold\}$/.test(pre) && next === "$") return "yukioshi"

  // Tool namespaces stay as upstream has them; per-user log files follow the program name.
  if (/namespace: "$/.test(pre) && next === ".") return null
  if (/^-local\.log/.test(post)) return "yukioshi"

  // The yukioshi:// scheme, and the project id file that is read in one place and written in another.
  if (/^:\/\//.test(post)) return "yukioshi"
  if (/path\.join\(dir, "$/.test(pre) && next === '"') return "yukioshi"
  if (/"win32" \? "yukioshi\.exe" : "$|\.exe" : "$/.test(pre) && /process\.platform/.test(pre)) return "yukioshi"

  // Identifiers and compound names.
  if ((IDENT.test(prev) && prev !== "$") || IDENT.test(next)) return null

  // Effect type ids.
  if (prev === "~" && next === "/") return "yukioshi"

  // Per-user directories.
  if (/\.(?:config|cache|local\/(?:share|state|cache))\/$/.test(pre)) return "yukioshi"
  if (/(?:\$HOME|~)\/\.$/.test(pre)) return "yukioshi"

  // System-wide configuration directories.
  if (/(?:\/etc|Application Support)\/$/.test(pre) || /"ProgramData", "$/.test(pre)) return "yukioshi"

  // Config files and directories. The fork looks up both names, so code keeps the upstream name here
  // and the lookup of the new name is a functional edit; only text shown to people is renamed.
  if (/^\.jsonc?(?![A-Za-z])/.test(post) || prev === ".") {
    if (prev === "." && next === "-") return null
    if (prose || /\{highlight\}\.?$/.test(pre)) return "yukioshi"
    if (/(?: in | via |your config \(|editing or creating .*)\.?$/.test(pre) && !comment) return "yukioshi"
    return null
  }

  // Files, hosts and attributes owned by the running program.
  if (/^\.(?:db|log|exe|rb|local|internal|sock|pid|lock|service|plist|desktop|ps1)(?![A-Za-z])/.test(post)) return "yukioshi"
  if (/^\.(?:client|run|session|version|channel|mode)["'=]/.test(post) && /["']$/.test(prev)) return "yukioshi"
  if (next === "." && /^\.[A-Za-z_]/.test(post)) return null

  // Well-known discovery path; provider, plugin and skill identifiers.
  if (/\.well-known\/$/.test(pre)) return null
  if (next === "-") {
    if (/^-(?:\$|["'] \+)/.test(post)) return "yukioshi"
    if (/^-ai(?![A-Za-z0-9_-])/.test(post)) return "yukioshi"
    if (/^-(?:bin|clipboard|darwin|debug|icon|install|linux|log-test|oauth-dummy-key|v2-icon|version|win32|windows)(?![A-Za-z])/.test(post)) return "yukioshi"
    if (/^-(?:owned|managed|specific|only)(?![A-Za-z])/.test(post)) return "YukiOshi"
    return null
  }
  if (prev === "-" || (prev === "=" && /[?&][\w-]+=$/.test(pre))) return null

  // Object keys. Optional properties too: they are read as .opencode, which also keeps its name.
  if (!prose && /(?:^|[{;,])\s*$/.test(pre) && /^\?:/.test(post)) return null
  if (/^\s*$/.test(pre) && /^:(?!\/)/.test(post)) return null

  // User agents and branch names: opencode/<version>, opencode/<worktree>. Anything else after a
  // slash is a provider/model id or a path.
  if (next === "/" || next === "\\") {
    if (/^\\?\/(?:\$|\\\$|\d|local\b|(?:beta|dev|latest|test)\/|\.\*|"|'|`|\/|\[|\()/.test(post)) return "yukioshi"
    if (/\bbranch\b/.test(pre) || /bin\/$/.test(pre)) return "yukioshi"
    return null
  }
  if (/bin\/$/.test(pre)) return "yukioshi"
  if (prev === "/") return prose || /\{highlight\}\/$/.test(pre) || /tmp_?dir\}?\/$/i.test(pre) ? "yukioshi" : null

  // Quoted literal.
  if (/["'`]/.test(prev) && next === prev) {
    if (/(?:x-title|x-source|http-x-title)["']?\]?\s*(?:\?\?=|=|:)\s*["'`]$/i.test(pre)) return "YukiOshi Code"
    if (/(?:user-agent)["']?\]?\)?(?:\.toBe\(|\s*[:=,]\s*)["'`]$/i.test(pre)) return "yukioshi"
    if (/(?:\b(?:serviceName|username|command|title|scriptName|DEFAULT_TITLE|app|binary|bin|sourceBinary)|\$0)["']?\s*[:=(]+\s*\[?["'`]$/.test(pre)) return "yukioshi"
    if (/_USERNAME.*(?:\?\? |withDefault\()["'`]$/.test(pre) || /\bor '$/.test(pre)) return "yukioshi"
    if (/(?:provides|conflicts)=\(["'`]$/.test(pre)) return "yukioshi"
    if (/new (?:MCP)?Client\(\{ name: ["'`]$/.test(pre) || /clientInfo: \{ name: ["'`]$/.test(pre)) return "yukioshi"
    if (/(?:tmpdir\(\)|store|ProgramData|programData|barePath|bareA|bareB|xdg[A-Z][A-Za-z]*!?|\.git["'`]|(?:data|cache|config|state)(?:Home|Dir)),\s*["'`]$/.test(pre)) return "yukioshi"
    if (/(?:uninstall|install|upgrade)["'`],\s*["'`]$/.test(pre) || /bin\.install ["'`]$/.test(pre) || /--formula.*["'`]$/.test(pre)) return "yukioshi"
    if (/(?:spawn|text|launch|which|exec|execFile|ENTRYPOINT|CMD)\s*\(?\s*\[?["'`]$/.test(pre)) return "yukioshi"
    if (/\bcmd === ["'`]$/.test(pre) || /"windows" \? .*: ["'`]$/.test(pre) || /input\.format, ["'`]$/.test(pre)) return "yukioshi"
    if (/^\s*["'`]$/.test(pre) && /^["'`]: ["'`]\.\/bin\//.test(post)) return "yukioshi"
    // OpenCode 2.x: program name, client names, launcher command and per-user subdirectories.
    if (/_CLI_NAME(?:: "'| : ")$/.test(pre) || /\bsourceCommand = .* : "$/.test(pre)) return "yukioshi"
    if (/(?:\bname \?\? |\bagent\(\{ name: |clientInfo \?\? \{ name: |\bclient_name: )["'`]$/.test(pre)) return "yukioshi"
    if (/(?:\bcommonDir|"\.cache"), "$/.test(pre)) return "yukioshi"
    if (/\bAPP = "$/.test(pre)) return "yukioshi"
    if (/(?:\.text\.includes|rows\[\d\]\.indexOf)\(["']$/.test(pre)) return "yukioshi"
    if (/"(?:bin|cache|config|data|state|\.config|share)", "$/.test(pre)) return "yukioshi"
    if (/"(?:name|title)": "$/.test(pre)) return "yukioshi"
    if (/\bAI_AGENT \|\|= ["'`]$/.test(pre)) return "yukioshi"
    if (prev === "`" && (prose || comment)) return "yukioshi"
    return null
  }

  // Bare identifier in code.
  if (!prose && !comment) {
    // A variable called opencode keeps its name where it is called, typed or passed on, as where it is declared.
    if (!/["'`#]/.test(pre) && (/^\(/.test(post) || /^>/.test(post) || /^\?\./.test(post) || /\?\.$/.test(pre) || (/^\s*$/.test(pre) && /^ = [(\w]/.test(post)) || /\btypeof $/.test(pre) || (/\w: $/.test(pre) && /^\s*[,})]/.test(post)))) return null
    if (/\bimport\s+$/.test(pre) && /^\s+from\b/.test(post)) return null
    if (/\b(?:const|let|var|function|yield\*|await|return|typeof|\.\.\.)\s*$/.test(pre) && /^\s*(?:[=;,)(\]}]|$)/.test(post)) return null
    if (/[({[,]\s*$/.test(pre) && /^\s*(?:[,)}\]]|:(?! ))/.test(post)) return null
    if (/^: /.test(post) && !/["'`#/*]/.test(pre)) return null
    if (/^,?\s*$/.test(post) && /^\s*$/.test(pre)) return null
  }

  // Command line usage and program output keep the executable's spelling.
  if (prev === "`" || CLI_WORD.test(post)) return "yukioshi"

  // Prose.
  if (/^(?:'s|\u00e2\u0080\u0099s)/.test(post)) return "YukiOshi"
  if (prose) return "YukiOshi"
  if (/(?:You are|name is|Login with|full|mean|stored|tool_output` in) $/.test(pre)) return "YukiOshi"
  if (/^ (?:does not|crash screen|TUI crashed|mode changes|changed history|Korean)/.test(post)) return "YukiOshi"
  if (/^# (?:Patches )?$/.test(pre) || /info "Building $/.test(pre)) return "YukiOshi"
  return "yukioshi"
}

function pascal(pre, post, line, ext) {
  const prev = pre.slice(-1)
  const next = post[0] ?? ""
  if (IDENT.test(prev) || IDENT.test(next)) return null
  if (PRODUCT.test(post)) return null
  // Signed into every push notification, so it is part of the wire format.
  if (/context = "$/.test(pre) && /^ mobile notifications/.test(post)) return null
  // A name alone on its line is an item of a multi-line import or export of the client's OpenCode namespace.
  if (!PROSE_EXT.has(ext) && /^\s*$/.test(pre) && /^,\s*$/.test(post)) return null
  if (/x-$/i.test(pre) && next === "-") return SERVICE_HEADER.test(post.toLowerCase()) ? null : "YukiOshi"
  // Namespace or class reference in code.
  if (/^\.[A-Za-z_]/.test(post)) return null
  if (/\bas $/.test(pre) || (/^\s*(?:import|export)\b/.test(line) && !/["'`]/.test(prev))) return null
  if (/= await import\(/.test(line)) return null
  if (next === prev && /["'`]/.test(prev)) {
    if (/(?:x-title|x-source|x-billing-invoke-origin)["']?\]?\s*(?:\?\?=|=|:)\s*["'`]$/i.test(pre)) return "YukiOshi Code"
    if (ext === ".webmanifest") return "YukiOshi Code"
    // Display name of the OpenCode provider and of the theme called OpenCode.
    if (/(?:\bname"?|\bopencode|integration\.name)\s*[:=]\s*["'`]$/.test(pre)) return null
    if (/(?:themes?: \[?|registerCustomTheme\(|theme (?:=|===) )["'`]$/.test(pre)) return null
  }
  if (/shiki $/.test(pre)) return null
  return "YukiOshi"
}

function title(pre, post) {
  const prev = pre.slice(-1)
  const next = post[0] ?? ""
  if (IDENT.test(prev) || IDENT.test(next) || next === "." || prev === "." || prev === "<" || next === "<") return null
  if (/x-$/i.test(pre) && next === "-") return SERVICE_HEADER.test(post.toLowerCase()) ? null : "Yukioshi"
  if (PRODUCT.test(post)) return null
  return /^class $/.test(pre.trimStart().slice(-6)) || /class $/.test(pre) ? "Yukioshi" : /^ [a-z]/.test(post) ? "YukiOshi" : null
}

function upper(pre, post) {
  // Credential variable of the OpenCode provider in the models catalog.
  if (/^_API_KEY(?![A-Z0-9_])/.test(post)) return null
  if (/[A-Za-z0-9]$/.test(pre)) return null
  if (/^[a-z]/.test(post)) return null
  return "YUKIOSHI"
}

const WORD = /opencode/gi

function rebrandLine(line, ext) {
  let out = ""
  let last = 0
  WORD.lastIndex = 0
  for (let m = WORD.exec(line); m; m = WORD.exec(line)) {
    const pre = line.slice(0, m.index)
    const post = line.slice(m.index + 8)
    const w = m[0]
    const r =
      w === "opencode"
        ? lower(pre, post, line, ext)
        : w === "OpenCode"
          ? pascal(pre, post, line, ext)
          : w === "OPENCODE"
            ? upper(pre, post)
            : w === "Opencode"
              ? title(pre, post)
              : null
    if (r === null) continue
    const [text, extra] = Array.isArray(r) ? r : [r, 0]
    out += line.slice(last, m.index) + text
    last = m.index + 8 + extra
  }
  return last === 0 && out === "" ? line : out + line.slice(last)
}

// Whole-string rewrites, applied before the word rules.
const URLS = [
  [/https:\/\/opencode\.ai\/install(?![\w.-])/g, `https://raw.githubusercontent.com/${REPO}/main/install`],
  [/https:\/\/opencode\.ai\/((?:desktop-)?theme\.json)/g, "https://yukioshi.com/$1"],
  [/((?:http-referer|client_uri)["']?\]?\s*(?:\?\?=|=|:)\s*["'`])https:\/\/opencode\.ai\/?(?=["'`])/gi, `$1${REPO_URL}`],
]
const REPOSITORY = [
  [/ghcr\.io\/anomalyco\/opencode(?![\w-])/g, `ghcr.io/${REPO.toLowerCase()}`],
  [/(?<![\w-])anomalyco\/opencode(?![\w#-])(?!(?:\.git)?\/(?:issues|pull|commit|discussions)\/[0-9a-f])/g, REPO],
]

export function rebrandText(text, ext) {
  return text
    .split("\n")
    .map((line) => {
      if (!/opencode/i.test(line)) return line
      // Licence notices are never altered, and context lines of a dependency patch must match the package.
      if (/copyright \(c\)/i.test(line)) return line
      if (ext === ".patch" && !line.startsWith("+")) return line
      let s = line
      for (const [re, to] of URLS) s = s.replace(re, to)
      for (const [re, to] of REPOSITORY) s = s.replace(re, to)
      return rebrandLine(s, ext)
    })
    .join("\n")
}

// Only the launcher is renamed. packages/opencode, provider files and the customize-opencode skill
// kept their paths in the fork.
export const rebrandPath = (p) => p.replace(/(^|\/)bin\/opencode(?=$|\.|-|\d)/, "$1bin/yukioshi")

export const isBinary = (buf) => buf.subarray(0, 8000).includes(0)

function* walk(root, rel = "") {
  const entries = fs.readdirSync(path.join(root, rel), { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))
  for (const e of entries) {
    if (rel === "" && e.name === ".git") continue
    const p = rel ? `${rel}/${e.name}` : e.name
    if (e.isDirectory()) yield* walk(root, p)
    else yield [p, e]
  }
}

function main() {
  const args = process.argv.slice(2)
  const at = args.indexOf("--report")
  const report = at >= 0 ? args.splice(at, 2)[1] : undefined
  const [src, dest] = args
  if (!src || !dest) {
    console.error("usage: rebrand.mjs <source-tree> <empty-destination> [--report <file.json>]")
    process.exit(2)
  }
  if (fs.existsSync(dest) && fs.readdirSync(dest).length > 0) {
    console.error(`destination is not empty: ${dest}`)
    process.exit(2)
  }
  const started = Date.now()
  const stats = { files: 0, binary: 0, symlinks: 0, changed: 0, renamed: [] }
  const taken = new Map()
  for (const [p, e] of walk(src)) {
    const target = rebrandPath(p)
    if (taken.has(target)) throw new Error(`path collision: ${p} and ${taken.get(target)} -> ${target}`)
    taken.set(target, p)
    if (target !== p) stats.renamed.push([p, target])
    const from = path.join(src, p)
    const to = path.join(dest, target)
    fs.mkdirSync(path.dirname(to), { recursive: true })
    stats.files++
    if (e.isSymbolicLink()) {
      stats.symlinks++
      fs.symlinkSync(fs.readlinkSync(from), to)
      continue
    }
    const buf = fs.readFileSync(from)
    let data = buf
    if (isBinary(buf)) stats.binary++
    else {
      const text = buf.latin1Slice()
      if (/opencode/i.test(text)) {
        const next = rebrandText(text, path.extname(p).toLowerCase())
        if (next !== text) {
          stats.changed++
          data = Buffer.from(next, "latin1")
        }
      }
    }
    fs.writeFileSync(to, data, { mode: fs.statSync(from).mode })
  }
  if (report) fs.writeFileSync(report, JSON.stringify(stats, null, 2))
  console.log(
    `${stats.files} files, ${stats.changed} changed, ${stats.renamed.length} renamed, ${stats.binary} binary, ${stats.symlinks} symlinks, ${Date.now() - started} ms`,
  )
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) main()
