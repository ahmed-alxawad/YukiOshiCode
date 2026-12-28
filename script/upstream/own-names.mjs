#!/usr/bin/env node
// Second pass after rebrand.mjs: gives YukiOshi's name to everything that is YukiOshi's own, also inside identifiers,
// ids and file names. What is left names the real OpenCode, on purpose:
//   its services, repository and npm package; its config names, which are still read; the agent that %opencode starts.
//
//   node script/upstream/own-names.mjs <tree> [--list]     changes the tree in place; --list prints what stays
import fs from "node:fs"
import path from "node:path"
import { pathToFileURL } from "node:url"

// Files about the real OpenCode, recorded traffic, and data that comes from outside.
const SKIP = [
  /^packages\/core\/(src|test)\/plugin\/provider\/claude-agent\//, // tool names inside saved Claude sessions
  /^packages\/agents\//,
  /(^|\/)background-agents?(\/|[-.])/,
  /^packages\/(cli|tui)\/(src|test)\/agents(\/|[-.])/,
  /^packages\/ai\/src\/providers\/(catalog|opencode)(\/|\.)/,
  /^packages\/core\/src\/(opencode-guard|voice|usage-limits|provider-packages\.generated)\.ts$/,
  /^packages\/core\/src\/(models-dev|database\/migration)\//,
  /^packages\/(ai|core)\/test\/.*(provider\/opencode|provider-opencode|opencode-guard|usage-limits)[\w-]*\.(recorded\.)?test\.ts$/,
  /^packages\/core\/src\/plugin\/provider\/(opencode|opencode-artifacts|opencode-watches|bifrost|gateway)\.ts$/,
  /(^|\/)(fixtures|recordings|__snapshots__)\//,
  /\.(snap|svg|patch|lock)$/,
  /config-v1\.json$/,
  // These test the provider of OpenCode's own service.
  /^packages\/ai\/(CHANGELOG\.md$|examples\/providers\/catalog|test\/(decision|media-input|provider-model|provider-settings|transcription)\.|test\/provider\/(decision|media-entrypoints)\.)/,
  /^packages\/tui\/test\/util\/connected-provider\.test\.ts$/,
]

// Kept words, each with what stands around it.
const KEEP = [
  /\w*opencodeai\b/gi, // a field of the public model catalogue
  /\bopencode-next\.db\b/g, // the database an old version left behind
  /\bopencode-link(?:-v1|\/1)[\w/:]*/g, // agreed between paired computers
  /\bOpenCode mobile notifications\b/g,
  /\bopencode-session-v1\b/g,
  /\$opencode_experimental_cwd\b/g, // stored with sessions
  /\bopencode\.shell\.\w+/g,
  /[\w.-]*\b(?:opencode\.ai|opncd\.ai)\b[\w./-]*/gi,
  /(?:anomalyco|sst)[/:]opencode[\w./#-]*/g,
  /@opencode\/pty[\w-]*/g,
  /\bopencode-pty\b/g,
  /\bopencode\.jsonc?\b/g,
  /(?<![\w)\]?.])\.opencode(?![\w-])/g, // the folder, not a member of an object
  /\.opencodeignore\b/g,
  /well-known\/opencode\b/g,
  /ai\.opencode\.managed/g,
  /\bopencode-[a-z]+-auth\b/g, // plugins of other people
  /\bopencode-(?:go|zen)\b/g,
  /\bOpenCode (?:Go|Zen|Console|Black|Enterprise)\b/g,
  /\bOPENCODE_API_KEY\b/g,
  /\bID\.opencode\b/g,
  /\bopencode\/[\w.-]+-[\w.-]*\d[\w.-]*/g, // provider/model
  /\b(?:originator|referrer|CLAUDE_CODE_ENTRYPOINT)\b["']?\s*[:=]\s*["']opencode["']/g, // what the sign-in was given to
  /\bproviders?\/opencode\b[\w./-]*/g, // code of its hosted provider
  /^\s*opencode: (?=schema\.make|OpenCodeProvider)/g,
  /["']opencode["'](?=\]\) \{$)/g, // the old project id file
]
// A line that already treats both names, such as a list of config folders or a sentence about where a file came from.
const namesBoth = (line) => {
  const words = line.replace(/@yukioshi\/[\w/-]+|yukioshi:\/\//g, "")
  return (
    (/\byukioshi\b/i.test(words) && /\bopencode\b/.test(words)) ||
    (!/^(import|export) /.test(line) && /\bYukiOshi\b/.test(words) && /\bOpenCode\b/.test(words)) ||
    /is where OpenCode saved/.test(line)
  )
}
const PROVIDER_ID = /(?:\b(?:providerID|integrationID|provider|integration\.connection\.\w+\(|ID\.make\()\s*(?:[:=]+|!==|===)?\s*)["']opencode["']/g

// Names that would clash with one YukiOshi already has, or say less than they could. Used in every file.
const OWN = [
  ["opencode-guard", "blocked-hosts"],
  ["isOpencodeHost as isBlockedHost", "isBlockedHost"],
  ["isOpencodeHost", "isBlockedHost"],
  ["opencode-worker", "yukioshi-worker"],
  ["OPENCODE_DISABLED_MESSAGE", "BLOCKED_HOST_MESSAGE"],
  ["OpencodeHostBlockedError", "BlockedHostError"],
  ["stripOpencodeProviders", "stripBlockedProviders"],
  ["assertNotOpencodeRequest", "assertNotBlockedRequest"],
  // "yukioshi" is another theme than OpenCode's "opencode".
  ["assets/opencode.json", "assets/original.json"],
  ["assets/v2/opencode", "assets/v2/original"],
  ["getOpenCodeTheme", "getOriginalTheme"],
  ["getOpenCodeClassicTheme", "getOriginalClassicTheme"],
  ["opencodeClassic", "originalClassic"],
  ["opencodeTheme", "originalTheme"],
  ["opencodeLight", "originalLight"],
  ["opencodeDark", "originalDark"],
  ["opencode-classic", "original-classic"],
  ['theme: { name: "opencode"', 'theme: { name: "original"'],
]
const THEME_FILE = /^packages\/tui\/(src|test)\/.*theme/

const WORDS = [
  ["opencode2", "yukioshi2"],
  ["opencode", "yukioshi"],
  ["openCode", "yukiOshi"],
  ["OpenCode", "YukiOshi"],
  ["Opencode", "YukiOshi"],
  ["OPENCODE", "YUKIOSHI"],
]

const replaceAll = (text, pairs) => pairs.reduce((out, [from, to]) => out.replaceAll(from, to), text)
const swap = (text) => replaceAll(text, WORDS)
const own = (text, file) =>
  THEME_FILE.test(file) ? replaceAll(text, OWN).replace(/(?<!["\'`/]\.)\bopencode(?=2?\b(?!\.json))/g, "original") : replaceAll(text, OWN)

export function ownNamesInText(source, file) {
  const text = own(source, file)
  if (skipped(file)) return text
  return text
    .split("\n")
    .map((line) => {
      if (!/opencode/i.test(line) || /copyright \(c\)|antigravity|\bagy\b|export \{ opencode \}/i.test(line)) return line
      if (namesBoth(line)) return line
      const kept = []
      const hide = (word) => `\u0000${kept.push(word) - 1}\u0000`
      let out = line
      for (const rule of [...KEEP, PROVIDER_ID]) out = out.replace(rule, hide)
      out = swap(out)
      // A kept piece can hold another one.
      while (/\u0000\d+\u0000/.test(out)) out = out.replace(/\u0000(\d+)\u0000/g, (_, index) => kept[Number(index)])
      return out
    })
    .join("\n")
}

export const skipped = (file) => SKIP.some((rule) => rule.test(file))
export const ownPath = (file) => {
  const renamed = replaceAll(file, OWN)
  return skipped(file) || /opencode-pty/.test(file) ? renamed : swap(renamed)
}

function* files(root, rel = "") {
  for (const entry of fs.readdirSync(path.join(root, rel), { withFileTypes: true })) {
    if (["node_modules", ".git", "dist", ".turbo"].includes(entry.name)) continue
    const file = rel ? `${rel}/${entry.name}` : entry.name
    if (entry.isDirectory()) yield* files(root, file)
    else if (entry.isFile()) yield file
  }
}

export function ownNames(root) {
  const left = []
  let changed = 0
  for (const file of [...files(root)].filter((name) => name.startsWith("packages/"))) {
    const from = path.join(root, file)
    const data = fs.readFileSync(from)
    if (data.subarray(0, 8000).includes(0)) continue
    const text = data.latin1Slice()
    const next = ownNamesInText(text, file)
    if (next !== text) {
      fs.writeFileSync(from, Buffer.from(next, "latin1"))
      changed++
    }
    const target = path.join(root, ownPath(file))
    if (target !== from) {
      if (fs.existsSync(target)) throw new Error(`exists already: ${target}`)
      fs.mkdirSync(path.dirname(target), { recursive: true })
      fs.renameSync(from, target)
    }
    if (/opencode/i.test(next)) left.push(ownPath(file))
  }
  return { changed, left }
}

if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href) {
  const { changed, left } = ownNames(path.resolve(process.argv[2] ?? "."))
  console.log(`${changed} files changed, ${left.length} still name OpenCode`)
  if (process.argv.includes("--list")) console.log(left.join("\n"))
}
