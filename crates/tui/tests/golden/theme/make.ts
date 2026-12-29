// Writes the theme goldens by running the real TypeScript theme code.
// Usage (from packages/tui, so bun finds the workspace packages):
//   bun <crate>/tests/golden/theme/make.ts <output folder>
// Writes resolved.json.gz, invalid.json and names.json into the output folder.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs"
import path from "node:path"
import { RGBA } from "../../../../../packages/theme/node_modules/@opentui/core"
import {
  allThemes,
  currentThemeName,
  parseTheme,
  setCustomThemes,
} from "../../../../../packages/tui/src/theme/index.ts"
import {
  parseThemeDocument,
  resolveThemeDocument,
  themeModes,
} from "../../../../../packages/theme/src/tui/index.ts"
import yukioshiV1 from "../../../../../packages/tui/src/theme/assets/yukioshi.json" with { type: "json" }


const outputFolder = process.argv[2]
if (!outputFolder) throw new Error("Give the output folder as the first argument")
mkdirSync(outputFolder, { recursive: true })

// generateSyntax passes its rules to the native renderer. The real syntax.ts is loaded from a copy in the temporary
// folder whose imports point at the same modules, with SyntaxStyle.fromTheme returning the rules instead.
const packagesTheme = new URL("../../../../../packages/theme/", import.meta.url).pathname
const opentuiCore = path.join(packagesTheme, "node_modules/@opentui/core")
const syntaxSource = readFileSync(path.join(packagesTheme, "src/tui/syntax.ts"), "utf8")
  .replace('from "@opentui/core"', `from ${JSON.stringify(opentuiCore)}`)
  .replace('from "./color.js"', `from ${JSON.stringify(path.join(packagesTheme, "src/tui/color.ts"))}`)
  .replace('from "./index.js"', `from ${JSON.stringify(path.join(packagesTheme, "src/tui/index.ts"))}`)
const syntaxFolder = path.join(process.env.TMPDIR ?? "/tmp", "yukioshi-theme-golden")
mkdirSync(syntaxFolder, { recursive: true })
const syntaxPath = path.join(syntaxFolder, "syntax-rules.ts")
writeFileSync(syntaxPath, syntaxSource)
const core = (await import(opentuiCore)) as { SyntaxStyle: { fromTheme: (rules: unknown) => unknown } }
core.SyntaxStyle.fromTheme = (rules) => rules
const { generateSyntax } = (await import(syntaxPath)) as {
  generateSyntax: (theme: unknown, owner: unknown) => unknown
}

const hex = (color: RGBA) => {
  const [r, g, b, a] = color.toInts()
  const two = (value: number) => value.toString(16).padStart(2, "0")
  return `#${two(r!)}${two(g!)}${two(b!)}${two(a!)}`
}

// The theme code loads its own copy of the colour class, so colours are recognised by shape, not by instanceof.
const isColor = (value: unknown): value is RGBA =>
  typeof value === "object" && value !== null && typeof (value as RGBA).toInts === "function"

// Every colour of a resolved view, keyed by the TypeScript property names joined with dots.
function flatten(view: Record<string, unknown>, prefix = "", out: Record<string, string> = {}) {
  for (const [key, value] of Object.entries(view)) {
    if (key === "hue" || key === "categorical" || typeof value === "function") continue
    const next = prefix ? `${prefix}.${key}` : key
    if (isColor(value)) out[next] = hex(value)
    else if (value && typeof value === "object") flatten(value as Record<string, unknown>, next, out)
  }
  return out
}

function hues(view: { hue: Record<string, Record<string, RGBA>>; categorical: readonly unknown[] }) {
  const out: Record<string, string> = {}
  for (const [name, scale] of Object.entries(view.hue)) {
    for (const [step, color] of Object.entries(scale)) out[`hue.${name}.${step}`] = hex(color as RGBA)
  }
  view.categorical.forEach((scale, index) => {
    const name = Object.entries(view.hue).find(([, candidate]) => candidate === scale)?.[0]
    out[`categorical.${index}`] = name ?? "?"
  })
  return out
}

type SyntaxRule = { scope: string[]; style: Record<string, unknown> & { foreground: RGBA } }
function syntaxRules(rules: SyntaxRule[]) {
  return rules.map((rule) => ({
    scope: rule.scope,
    fg: hex(rule.style.foreground),
    bg: isColor(rule.style.background) ? hex(rule.style.background) : null,
    bold: rule.style.bold === true,
    italic: rule.style.italic === true,
    underline: rule.style.underline === true,
  }))
}

// Same steps as loadTheme in packages/tui/src/context/theme.tsx.
function loadTheme(source: Record<string, unknown>, name: string, requested: "dark" | "light", newDesigns: boolean) {
  const document = parseTheme(source, name, { newDesigns })
  const modes = themeModes(document)
  const mode = modes.includes(requested) ? requested : (modes[0] ?? requested)
  return { modes, mode, theme: resolveThemeDocument(document, mode) }
}

const themes = allThemes() as Record<string, Record<string, unknown>>
const names = Object.keys(themes).filter((name) => name !== "system").sort()

const resolved = []
for (const name of names) {
  for (const newDesigns of [false, true]) {
    for (const requested of ["light", "dark"] as const) {
      const document = parseTheme(themes[name]!, name, { newDesigns })
      const modes = themeModes(document)
      const mode = modes.includes(requested) ? requested : (modes[0] ?? requested)
      const view = resolveThemeDocument(document, mode)
      const dialog = view.surface("dialog")
      const footer = view.surface("dialog.footer")
      resolved.push({
        theme: name,
        newDesigns,
        requested,
        modes,
        mode,
        base: { ...flatten(view as unknown as Record<string, unknown>), ...hues(view) },
        dialog: flatten(dialog as unknown as Record<string, unknown>),
        footer: flatten(footer as unknown as Record<string, unknown>),
        syntax: syntaxRules(generateSyntax(view, {}) as SyntaxRule[]),
      })
    }
  }
}

function attempt(action: () => unknown) {
  try {
    action()
    return null
  } catch (error) {
    return error instanceof Error ? error.message : String(error)
  }
}

const invalidCases: { name: string; description: string; input: unknown; error: string | null }[] = []
const addInvalid = (description: string, input: unknown, name = "theme") => {
  invalidCases.push({ name, description, input, error: attempt(() => parseTheme(input as never, name)) })
}

const yukioshiDocument = yukioshiV1 as Record<string, any>
const clone = <T>(value: T): T => structuredClone(value)

addInvalid("empty object", {})
addInvalid("unknown version marker", { version: 3 })
addInvalid("empty categorical", { light: { categorical: [] } }, "invalid-v2")
addInvalid("v1 circular defs", (() => {
  const source = clone(yukioshiDocument)
  source.defs = { ...source.defs, one: "two", two: "one" }
  source.theme.primary = "one"
  return source
})())
addInvalid("v1 missing reference", (() => {
  const source = clone(yukioshiDocument)
  source.theme.primary = "nowhere"
  return source
})())
addInvalid("v1 bad hex", (() => {
  const source = clone(yukioshiDocument)
  source.theme.primary = "#12345"
  return source
})())

const minimalHue = {
  accent: { 100: "#101010", 200: "#202020", 300: "#303030", 400: "#404040", 500: "#505050", 600: "#606060", 700: "#707070", 800: "#808080", 900: "#909090" },
  interactive: { 100: "#101820", 200: "#202830", 300: "#303840", 400: "#404850", 500: "#505860", 600: "#606870", 700: "#707880", 800: "#808890", 900: "#909898" },
  neutral: { 100: "#f0f0f0", 200: "#e0e0e0", 300: "#d0d0d0", 400: "#c0c0c0", 500: "#b0b0b0", 600: "#a0a0a0", 700: "#909090", 800: "#202020", 900: "#101010" },
}
const v2Base = (overrides: Record<string, unknown> = {}) => ({
  categorical: ["accent", "interactive"],
  text: {
    base: "$hue.neutral.100",
    muted: "$hue.neutral.300",
    faint: "$hue.neutral.400",
    selection: "$hue.neutral.200",
    action: {
      primary: { base: "$text.base", $focused: "$text.base", $disabled: "$text.muted" },
      secondary: { base: "$text.muted" },
      destructive: { base: "#ff0000" },
    },
    formfield: { base: "$text.base" },
    feedback: {
      error: { base: "#ff5555" },
      warning: { base: "#ffaa00" },
      success: { base: "#55ff55" },
      info: { base: "#55aaff" },
    },
  },
  background: {
    base: "$hue.neutral.900",
    raised: { base: "$hue.neutral.800", high: "$hue.neutral.700", max: "$hue.neutral.600" },
    action: { primary: { base: "transparent" }, secondary: { base: "transparent" }, destructive: { base: "#ff0000" } },
    formfield: { base: "$background.base" },
    feedback: { error: { base: "$background.base" }, warning: { base: "$background.base" }, success: { base: "$background.base" }, info: { base: "$background.base" } },
  },
  border: { base: "$hue.neutral.700" },
  scrollbar: { base: "$hue.neutral.600" },
  diff: {
    text: { added: "#00ff00", removed: "#ff0000", context: "#888888", hunkHeader: "#00ffff" },
    background: { added: "#003300", removed: "#330000", context: "#000000" },
    highlight: { added: "#005500", removed: "#550000" },
    lineNumber: { text: "#777777", background: { added: "#002200", removed: "#220000" } },
  },
  syntax: Object.fromEntries(["comment", "keyword", "function", "variable", "string", "number", "type", "operator", "punctuation"].map((key) => [key, "$hue.accent.300"])),
  markdown: Object.fromEntries(["text", "heading", "link", "linkText", "code", "blockQuote", "emphasis", "strong", "horizontalRule", "listItem", "listEnumeration", "image", "imageText", "codeBlock"].map((key) => [key, "$hue.accent.300"])),
  ...overrides,
})
const v2Mode = (overrides: Record<string, unknown> = {}) => ({ hue: minimalHue, ...overrides })

addInvalid("v2 missing semantic hue", { base: v2Base({}), light: { hue: { accent: minimalHue.accent, neutral: minimalHue.neutral } } }, "v2-missing-hue")
addInvalid("v2 circular hue", { base: v2Base({}), light: v2Mode({ hue: { ...minimalHue, accent: "$hue.interactive", interactive: "$hue.accent" } }) }, "v2-circular-hue")
addInvalid("v2 missing hue alias", { base: v2Base({}), light: v2Mode({ hue: { ...minimalHue, accent: "$hue.nothing" } }) }, "v2-missing-alias")
addInvalid("v2 unknown hue step", { base: v2Base({}), light: v2Mode({ hue: { ...minimalHue, accent: { ...minimalHue.accent, 150: "#ffffff" } } }) }, "v2-unknown-step")
addInvalid("v2 categorical hue missing", { base: v2Base({ categorical: ["nothing"] }), light: v2Mode() }, "v2-categorical")
addInvalid("v2 circular theme reference", { base: v2Base({ text: { ...(v2Base().text as object), base: "$text.muted", muted: "$text.base" } }), light: v2Mode() }, "v2-circular-theme")
addInvalid("v2 reference to missing token", { base: v2Base({ border: { base: "$nothing.here" } }), light: v2Mode() }, "v2-missing-token")
addInvalid("v2 reference to a non-colour", { base: v2Base({ border: { base: "$text" } }), light: v2Mode() }, "v2-not-colour")
addInvalid("v2 bad hex in mode", { base: v2Base({}), light: v2Mode({ text: { base: "#12345" } }) }, "v2-bad-hex")
addInvalid("v2 hue reference as colour", { base: v2Base({ border: { base: "$hue.accent" } }), light: v2Mode() }, "v2-hue-scale-colour")
addInvalid("v2 unknown hue step, base mode", { base: v2Base({}), light: v2Mode({ hue: { ...minimalHue, neutral: { ...minimalHue.neutral, 950: "#000000" } } }) }, "v2-unknown-step-neutral")
addInvalid("v2 hue alias to scale without step", { base: v2Base({ border: { base: "$hue.neutral" } }), light: v2Mode() }, "v2-hue-no-step")

const names_ = [] as { input: string; themes: string; result: string }[]
const nameCases: [string, Record<string, unknown>, string][] = [
  ["original", themes, "builtin"],
  ["opencode", themes, "builtin"],
  ["opencode2", themes, "builtin"],
  ["opencode-classic", themes, "builtin"],
  ["yukioshi", themes, "builtin"],
  ["missing-theme", themes, "builtin"],
  ["original-classic", themes, "builtin"],
  ["opencode", { opencode: { user: true } }, "user-opencode"],
  ["opencode-classic", { "opencode-classic": { user: true } }, "user-opencode-classic"],
]
for (const [input, sources, label] of nameCases) names_.push({ input, themes: label, result: currentThemeName(input, sources) })

// Selection: the same steps as the selected memo in packages/tui/src/context/theme.tsx.
function select(sources: Record<string, unknown>, active: string, requested: "dark" | "light", newDesigns: boolean) {
  const resolvedName = currentThemeName(active, sources)
  const name = sources[resolvedName] ? resolvedName : "yukioshi"
  try {
    const loaded = loadTheme(sources[name] as Record<string, unknown>, name, requested, newDesigns && name !== "yukioshi")
    return { name, mode: loaded.mode, error: null }
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    if (name === "yukioshi") throw error
    const fallback = loadTheme(sources.yukioshi as Record<string, unknown>, "yukioshi", requested, false)
    return { name: "yukioshi", mode: fallback.mode, error: message }
  }
}

const selection: unknown[] = []
const activeNames = ["yukioshi", "original", "opencode", "opencode2", "opencode-classic", "vesper", "missing-theme", ""]
for (const active of activeNames) {
  for (const requested of ["light", "dark"] as const) {
    for (const newDesigns of [false, true]) {
      selection.push({ active, requested, newDesigns, outcome: select(themes, active, requested, newDesigns) })
    }
  }
}
// A broken custom theme falls back to yukioshi and reports its error.
const customSources = { broken: { base: { categorical: ["x"] } }, "dark-only": { base: v2Base({}), dark: v2Mode() } }
setCustomThemes(customSources)
const withCustom = allThemes() as Record<string, Record<string, unknown>>
for (const active of ["broken", "dark-only"]) {
  for (const requested of ["light", "dark"] as const) {
    selection.push({ active, requested, newDesigns: false, outcome: select(withCustom, active, requested, false), custom: true })
  }
}

const withoutKey = (object: Record<string, unknown>, key: string) => {
  const copy = { ...object }
  delete copy[key]
  return copy
}
addInvalid("v2 missing syntax token in base", { base: v2Base({ syntax: withoutKey(v2Base().syntax as Record<string, unknown>, "comment") }), light: v2Mode() }, "v2-missing-syntax")
addInvalid("v2 missing border in base", { base: withoutKey(v2Base(), "border"), light: v2Mode() }, "v2-missing-border")
addInvalid("v2 hue scale missing step 900", { base: v2Base({}), light: v2Mode({ hue: { ...minimalHue, accent: withoutKey(minimalHue.accent, "900") } }) }, "v2-missing-step")
addInvalid("v2 bad hue colour", { base: v2Base({}), light: v2Mode({ hue: { ...minimalHue, accent: { ...minimalHue.accent, 500: "#zzzzzz" } } }) }, "v2-bad-hue")
addInvalid("v2 unknown extra key is dropped", { base: v2Base({ extra: { nested: 1 }, border: { base: "#123456", stray: "not a colour" } }), light: v2Mode({ stray: 5 }) }, "v2-extra-keys")
addInvalid("v2 empty categorical name", { base: v2Base({ categorical: [""] }), light: v2Mode() }, "v2-empty-name")
addInvalid("v2 empty mode object", { base: v2Base({}), light: {} }, "v2-empty-mode")
addInvalid("v2 base without categorical", { base: withoutKey(v2Base(), "categorical"), light: v2Mode() }, "v2-no-categorical")
addInvalid("v2 colour reference without name", { base: v2Base({ border: { base: "$" } }), light: v2Mode() }, "v2-empty-reference")
addInvalid("v2 only dark mode given, bad light is absent", { base: v2Base({}), dark: v2Mode() }, "v2-dark-only")
addInvalid("v2 light value number", { base: v2Base({ border: { base: 7 } }), light: v2Mode() }, "v2-number-colour")

writeFileSync(path.join(outputFolder, "resolved.json.gz"), Bun.gzipSync(JSON.stringify(resolved) + "\n", { level: 9 }))
writeFileSync(path.join(outputFolder, "invalid.json"), JSON.stringify(invalidCases, null, 1) + "\n")
writeFileSync(path.join(outputFolder, "names.json"), JSON.stringify({ names: names_, custom: customSources, selection }, null, 1) + "\n")
console.log(`resolved ${resolved.length} cases, invalid ${invalidCases.length}, names ${names_.length}, selection ${selection.length}`)
