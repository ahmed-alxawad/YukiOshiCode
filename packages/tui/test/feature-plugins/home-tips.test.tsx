/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { readdirSync, readFileSync } from "node:fs"
import { join } from "node:path"
import { RGBA } from "@opentui/core"
import { testRender } from "@opentui/solid"
import type { Plugin } from "@yukioshi/plugin/tui"
import { HomeTips } from "../../src/feature-plugins/home/tips"
import { parseTip, Tips } from "../../src/feature-plugins/home/tips-view"

const SRC = join(import.meta.dir, "..", "..", "src")
const color = RGBA.fromInts(200, 200, 200)

function sources(dir: string): string {
  return readdirSync(dir, { withFileTypes: true })
    .map((entry) => {
      const path = join(dir, entry.name)
      if (entry.isDirectory()) return sources(path)
      return /\.tsx?$/.test(entry.name) ? readFileSync(path, "utf8") : ""
    })
    .join("\n")
}

function context(options: { hidden?: boolean } = {}) {
  return {
    location: { directory: "/workspace" },
    theme: {
      text: { base: color, muted: color, feedback: { warning: { base: color } } },
    },
    storage: {
      store: (_key: string, input: { initial: object }) => [{ ...input.initial, hidden: options.hidden ?? false }, () => {}],
    },
    keymap: {
      layer: () => {},
      shortcuts: () => [],
    },
    data: {
      location: {
        integration: { list: () => [] },
        provider: { list: () => [] },
        model: { list: () => [] },
      },
    },
    ui: { dialog: { clear: () => {} } },
  } as unknown as Plugin.Context
}

test("tip text keeps its highlighted parts", () => {
  expect(parseTip("Run {highlight}/connect{/highlight} to sign in")).toEqual([
    { text: "Run ", highlight: false },
    { text: "/connect", highlight: true },
    { text: " to sign in", highlight: false },
  ])
})

test("every slash command a tip names is registered by the program", () => {
  // Tips name commands as `/name` inside highlight markers; each one must be a command name in the source.
  const tipsSource = readFileSync(join(SRC, "feature-plugins", "home", "tips-view.tsx"), "utf8")
  const named = [...tipsSource.matchAll(/\{highlight\}\/([a-z]+)\{\/highlight\}/g)].map((match) => match[1]!)
  const commandsInTips = [...tipsSource.matchAll(/\/([a-z]+)\{\/highlight\}|commandText\("\/([a-z]+)"/g)].map(
    (match) => match[1] ?? match[2]!,
  )
  const all = [...new Set([...named, ...commandsInTips])]
  expect(all.length).toBeGreaterThan(5)
  const registered = sources(SRC)
  for (const name of all) {
    expect({ name, found: registered.includes(`"${name}"`) }).toEqual({ name, found: true })
  }
})

test("home tips show a sign-in tip before a provider is connected", async () => {
  const app = await testRender(() => <HomeTips context={context()} />, { width: 80, height: 6 })
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).toContain("Tip")
    expect(app.captureCharFrame()).toContain("/connect")
  } finally {
    app.renderer.destroy()
  }
})

test("hidden tips leave the home screen empty", async () => {
  const app = await testRender(() => <HomeTips context={context({ hidden: true })} />, { width: 80, height: 6 })
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).not.toContain("Tip")
  } finally {
    app.renderer.destroy()
  }
})

test("the tip component renders without a connected provider", async () => {
  const app = await testRender(() => <Tips context={context()} connected={false} />, { width: 80, height: 3 })
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).toContain("/connect")
  } finally {
    app.renderer.destroy()
  }
})
