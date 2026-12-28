/**
 * Golden cases for the glob and grep tools. Every expected value is produced by running the real TypeScript code
 * (packages/core) on temporary folders; nothing here is typed in by hand. The data is made up, and the temporary
 * folders appear in the output only as the placeholders <TMP> and <OUT>.
 *
 * Run from the tools crate of the TypeScript worktree, with a temporary folder holding links from the package
 * names to the packages (outside the repository):
 *   export TMPDIR=<temp folder>
 *   NODE_PATH=<temp folder>/golden-modules:<worktree>/packages/core/node_modules bun crates/tools/tests/golden/search/make.ts
 */
// Moves HOME, XDG and the database into temporary folders; must load before anything else.
import "../../../../../packages/core/test/preload.ts"
import fs from "node:fs"
import path from "node:path"
import { Effect, Layer } from "../../../../../packages/core/node_modules/effect/dist/index.js"
import { AppNodeBuilder } from "../../../../../packages/core/src/effect/app-node-builder.ts"
import { LayerNode } from "../../../../../packages/util/src/effect/layer-node.ts"
import { makeLocationNode } from "../../../../../packages/util/src/effect/app-node.ts"
import { Config } from "../../../../../packages/core/src/config.ts"
import { Environment } from "../../../../../packages/core/src/environment/index.ts"
import { FileAccess } from "../../../../../packages/core/src/file-access.ts"
import { Flag } from "../../../../../packages/core/src/flag.ts"
import { Location } from "../../../../../packages/core/src/location.ts"
import { Permission } from "../../../../../packages/core/src/permission.ts"
import { Ripgrep } from "../../../../../packages/core/src/ripgrep.ts"
import { AbsolutePath } from "../../../../../packages/core/src/schema.ts"
import { Session } from "../../../../../packages/core/src/session.ts"
import { Tool } from "../../../../../packages/core/src/tool.ts"
import { GlobTool } from "../../../../../packages/core/src/tool/plugin/glob.ts"
import { GrepTool } from "../../../../../packages/core/src/tool/plugin/grep.ts"
import { executeTool, registerToolPlugin, toolDefinitions, toolIdentity } from "../../../../../packages/core/test/lib/tool"
import { permissionLayer } from "../../../../../packages/core/test/lib/permission"
import { location } from "../../../../../packages/core/test/fixture/location"
import { tmpdir } from "../../../../../packages/core/test/fixture/tmpdir"

const here = path.dirname(new URL(import.meta.url).pathname)
const sessionID = Session.ID.make("ses_golden_search")

type Bytes = { text: string } | { base64: string } | { dir: true }

interface Case {
  name: string
  tool: "glob" | "grep"
  tree: string
  input: Record<string, unknown>
  links?: Record<string, string>
  outside?: Record<string, Bytes>
  deny?: string
}

// ---------------------------------------------------------------------------------------------------------------
// Trees. Each one is written to a fresh temporary folder for every case that names it.

const trees: Record<string, Record<string, Bytes>> = {
  basic: {
    "src/main.ts": { text: "needle one\nplain\n" },
    "src/util.ts": { text: "const needle = 2;\nneedle again\n" },
    "src/app.tsx": { text: "export {}\n" },
    "src/.secret.ts": { text: "needle hidden\n" },
    "docs/guide.md": { text: "Needle in docs\n" },
    "docs/nested/deep.md": { text: "deep needle\n" },
    "notes.txt": { text: "a needle\nno\n" },
    "-dash.txt": { text: "needle dash\n" },
    ".hidden/inner.ts": { text: "needle hidden dir\n" },
    ".git/config": { text: "needle git\n" },
    ".npmrc": { text: "token=needle\n" },
    "id_rsa": { text: "needle key\n" },
    "unicode.txt": { text: "caf\u00e9 needle \u{1F600}\n" },
    "latin1.bin": { base64: Buffer.from("needle caf\u00e9\n", "latin1").toString("base64") },
    "emptydir": { dir: true },
  },
  many: Object.fromEntries(
    Array.from({ length: 30 }, (_, index) => [`many/f${String(index).padStart(2, "0")}.txt`, { text: "needle k\n" }]),
  ),
  wide: {
    "wide.txt": {
      text: `Cloudflare${"x".repeat(70 * 1024)}\n${"y".repeat(35 * 1024)}Cloudflare${"y".repeat(35 * 1024)}Cloudflare\n${"z".repeat(35 * 1024)}Cloudflare\n`,
    },
    "emoji.txt": {
      text: `${"x".repeat(1_999)}\u{1F600}${"x".repeat(999)}tail${"x".repeat(2_000)}\n${"x".repeat(2_000)}tail${"x".repeat(995)}\u{1F600}${"x".repeat(2_000)}\n`,
    },
    "many.txt": { text: Array.from({ length: 120 }, (_, index) => `needle row ${index}`).join("\n") + "\n" },
  },
  empty: { "emptydir": { dir: true }, "readme.md": { text: "nothing here\n" } },
  // Enough matching lines to pass the output byte limit, so the output is cut at whole matches.
  long: {
    "long.txt": { text: Array.from({ length: 200 }, (_, index) => `needle ${index} ${"x".repeat(400)}`).join("\n") + "\n" },
    "second.txt": { text: Array.from({ length: 40 }, (_, index) => `needle second ${index}`).join("\n") + "\n" },
  },
}

const outsideTree: Record<string, Bytes> = {
  "outside.txt": { text: "needle outside\n" },
  "more/inner.txt": { text: "needle inner\n" },
}

const bytesOf = (value: Bytes): Buffer | undefined =>
  "text" in value ? Buffer.from(value.text, "utf8") : "base64" in value ? Buffer.from(value.base64, "base64") : undefined

const expand = (value: string, tmp: string, out: string) => value.replaceAll("<TMP>", tmp).replaceAll("<OUT>", out)
const collapse = (value: string, tmp: string, out: string) => value.replaceAll(tmp, "<TMP>").replaceAll(out, "<OUT>")

const writeTree = (root: string, files: Record<string, Bytes>) => {
  for (const [name, value] of Object.entries(files)) {
    const target = path.join(root, name)
    if ("dir" in value) {
      fs.mkdirSync(target, { recursive: true })
      continue
    }
    fs.mkdirSync(path.dirname(target), { recursive: true })
    fs.writeFileSync(target, bytesOf(value)!)
  }
}

const searchNode = makeLocationNode({
  name: "golden/search-tool-plugins",
  layer: Layer.effectDiscard(Effect.all([registerToolPlugin(GlobTool.Plugin), registerToolPlugin(GrepTool.Plugin)])),
  deps: [Config.node, Environment.node, FileAccess.node, Flag.node, Location.node, Permission.node, Ripgrep.node, Tool.node],
})

/** Runs one call on the real glob or grep tool and returns what the model and the user see. */
const runCase = async (item: Case) => {
  const tmp = await tmpdir("yukioshi-golden-")
  const out = await tmpdir("yukioshi-golden-out-")
  try {
    writeTree(tmp.path, trees[item.tree]!)
    writeTree(out.path, item.outside ?? {})
    for (const [link, target] of Object.entries(item.links ?? {})) {
      fs.symlinkSync(expand(target, tmp.path, out.path), path.join(tmp.path, link))
    }
    const asks: Array<Record<string, unknown>> = []
    const permission = permissionLayer({
      assert: (input) =>
        Effect.sync(() => {
          asks.push({
            action: input.action,
            resources: input.resources,
            save: input.save,
            metadata: input.metadata ?? null,
          })
        }).pipe(
          Effect.andThen(
            input.action === item.deny
              ? Effect.fail(new Permission.BlockedError({ rules: [], permission: input.action, resources: input.resources }))
              : Effect.void,
          ),
        ),
    })
    const activeLocation = Layer.succeed(
      Location.Service,
      Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })),
    )
    const input = JSON.parse(expand(JSON.stringify(item.input), tmp.path, out.path))
    const call = {
      sessionID,
      ...toolIdentity,
      call: { type: "tool-call" as const, id: "call-golden", name: item.tool, input },
    }
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      return yield* executeTool(registry, call)
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, searchNode]), [
          Config.node.replace(Config.testLayer()),
          Location.node.replace(activeLocation),
          Permission.node.replace(permission),
        ]),
      ),
    )
    const result = await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
    const expect = {
      status: result.status,
      text: result.status === "completed" ? (result.content?.[0] as { text?: string } | undefined)?.text ?? null : null,
      metadata: result.status === "completed" ? (result.metadata ?? null) : null,
      error: result.status === "error" ? result.error.message : null,
      asks,
    }
    const text = collapse(JSON.stringify(expect), tmp.path, out.path)
    // ripgrep walks folders in parallel, so which files fill a limit is not fixed. Where the tree holds protected
    // files, the limit also decides what is left after filtering; such a case is compared by its shape only.
    const orderDependent = item.tree === "basic" && item.input.limit !== undefined
    return { name: item.name, tool: item.tool, tree: item.tree, input: item.input, links: item.links ?? {}, outside: item.outside ? "outside" : null, deny: item.deny ?? null, orderDependent, ...JSON.parse(text) }
  } finally {
    await tmp[Symbol.asyncDispose]()
    await out[Symbol.asyncDispose]()
  }
}

/** The definitions the registry gives the model for glob and grep. */
const describe = async () => {
  const tmp = await tmpdir("yukioshi-golden-")
  try {
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      return yield* toolDefinitions(registry)
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, searchNode]), [
          Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })))),
          Permission.node.replace(permissionLayer()),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    )
    const all = await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
    return {
      glob: all.find((definition) => definition.name === "glob"),
      grep: all.find((definition) => definition.name === "grep"),
    }
  } finally {
    await tmp[Symbol.asyncDispose]()
  }
}

// ---------------------------------------------------------------------------------------------------------------
// The cases. Patterns and options are combined in loops, so every combination is run by the real tools.

const cases: Case[] = []
const add = (item: Case) => cases.push(item)

const globPatterns = ["*", "**/*.ts", "*.txt", "src/*", "**/*", "[", "-dash*", "**/*.{md,txt}", "nomatch*", "*.TXT"]
for (const pattern of globPatterns)
  for (const hidden of [undefined, true])
    for (const scope of [undefined, "src", "notes.txt", "missing"])
      add({
        name: `glob ${pattern} hidden=${hidden} path=${scope}`,
        tool: "glob",
        tree: "basic",
        input: { pattern, ...(hidden === undefined ? {} : { hidden }), ...(scope === undefined ? {} : { path: scope }) },
      })

for (const limit of [1, 2, 5, 100])
  for (const hidden of [undefined, true])
    add({ name: `glob ** limit=${limit} hidden=${hidden}`, tool: "glob", tree: "basic", input: { pattern: "**/*", limit, ...(hidden === undefined ? {} : { hidden }) } })

for (const limit of [1, 10, 30]) add({ name: `glob many limit=${limit}`, tool: "glob", tree: "many", input: { pattern: "**/*.txt", limit } })
add({ name: "glob empty directory", tool: "glob", tree: "empty", input: { pattern: "*", path: "emptydir" } })
add({ name: "glob empty result", tool: "glob", tree: "empty", input: { pattern: "*.rs" } })

add({ name: "glob through link out of project", tool: "glob", tree: "basic", links: { linked: "<OUT>" }, outside: outsideTree, input: { pattern: "**/*.txt", path: "linked" } })
add({ name: "glob outside directory", tool: "glob", tree: "basic", outside: outsideTree, input: { pattern: "**/*.txt", path: "<OUT>" } })
add({ name: "glob outside directory limit", tool: "glob", tree: "basic", outside: outsideTree, input: { pattern: "*", path: "<OUT>", limit: 1 } })
add({ name: "glob denied outside directory", tool: "glob", tree: "basic", outside: outsideTree, deny: "external_directory", input: { pattern: "*", path: "<OUT>" } })
add({ name: "glob denied", tool: "glob", tree: "basic", deny: "glob", input: { pattern: "*" } })
add({ name: "glob denied with path", tool: "glob", tree: "basic", deny: "glob", input: { pattern: "*.ts", path: "src" } })

const grepPatterns = ["needle", "Needle", "needle|plain", "[", "-n", "a.c", "\\d+", "caf\u00e9", "x{3}"]
for (const pattern of grepPatterns)
  for (const literal of [undefined, true])
    add({
      name: `grep ${pattern} literal=${literal}`,
      tool: "grep",
      tree: "basic",
      input: { pattern, ...(literal === undefined ? {} : { literal }) },
    })

for (const pattern of ["needle", "Needle"])
  for (const caseSensitive of [undefined, false])
    for (const scope of [undefined, "src", "notes.txt", "missing"])
      add({
        name: `grep ${pattern} caseSensitive=${caseSensitive} path=${scope}`,
        tool: "grep",
        tree: "basic",
        input: {
          pattern,
          ...(caseSensitive === undefined ? {} : { caseSensitive }),
          ...(scope === undefined ? {} : { path: scope }),
        },
      })

for (const include of ["*.ts", "*.{ts,tsx}", "[", "*.md", "-dash*"])
  for (const scope of [undefined, "src"])
    add({
      name: `grep include ${include} path=${scope}`,
      tool: "grep",
      tree: "basic",
      input: { pattern: "needle", include, ...(scope === undefined ? {} : { path: scope }) },
    })

for (const limit of [1, 2, 3, 5, 100]) add({ name: `grep needle limit=${limit}`, tool: "grep", tree: "basic", input: { pattern: "needle", limit } })
for (const limit of [1, 10, 29, 30, 31]) add({ name: `grep many limit=${limit}`, tool: "grep", tree: "many", input: { pattern: "needle", limit } })
add({ name: "grep many default limit", tool: "grep", tree: "many", input: { pattern: "needle" } })
add({ name: "grep many 120 rows limit 100", tool: "grep", tree: "wide", input: { pattern: "needle row", limit: 100 } })

add({ name: "grep output byte limit", tool: "grep", tree: "long", input: { pattern: "needle", limit: 100 } })
add({ name: "grep output byte limit, 240 matches", tool: "grep", tree: "long", input: { pattern: "needle", limit: 300 } })
add({ name: "grep wide previews", tool: "grep", tree: "wide", input: { pattern: "Cloudflare" } })
add({ name: "grep wide previews limit 2", tool: "grep", tree: "wide", input: { pattern: "Cloudflare", limit: 2 } })
add({ name: "grep multibyte previews", tool: "grep", tree: "wide", input: { pattern: "tail" } })
add({ name: "grep emoji literal", tool: "grep", tree: "wide", input: { pattern: "\u{1F600}", literal: true } })

add({ name: "grep single file path", tool: "grep", tree: "basic", input: { pattern: "needle", path: "notes.txt" } })
add({ name: "grep dash file name", tool: "grep", tree: "basic", input: { pattern: "-n", path: "-dash.txt" } })
add({ name: "grep dash pattern", tool: "grep", tree: "basic", input: { pattern: "-dash" } })
add({ name: "grep latin1 file", tool: "grep", tree: "basic", input: { pattern: "needle", path: "latin1.bin" } })
add({ name: "grep protected file named explicitly", tool: "grep", tree: "basic", input: { pattern: "token", path: ".npmrc" } })
add({ name: "grep protected key file", tool: "grep", tree: "basic", input: { pattern: "key", path: "id_rsa" } })
add({ name: "grep hidden directory", tool: "grep", tree: "basic", input: { pattern: "hidden", path: ".hidden" } })
add({ name: "grep missing path", tool: "grep", tree: "basic", input: { pattern: "needle", path: "missing" } })
add({ name: "grep invalid regex open paren", tool: "grep", tree: "basic", input: { pattern: "(" } })
add({ name: "grep invalid regex star", tool: "grep", tree: "basic", input: { pattern: "*" } })
add({ name: "grep no match", tool: "grep", tree: "basic", input: { pattern: "zzz-none" } })

add({ name: "grep through link out of project", tool: "grep", tree: "basic", links: { linked: "<OUT>" }, outside: outsideTree, input: { pattern: "needle", path: "linked" } })
add({ name: "grep link file out of project", tool: "grep", tree: "basic", links: { "out.txt": "<OUT>/outside.txt" }, outside: outsideTree, input: { pattern: "needle", path: "out.txt" } })
add({ name: "grep outside directory", tool: "grep", tree: "basic", outside: outsideTree, input: { pattern: "needle", path: "<OUT>" } })
add({ name: "grep outside file", tool: "grep", tree: "basic", outside: outsideTree, input: { pattern: "needle", path: "<OUT>/outside.txt" } })
add({ name: "grep denied outside directory", tool: "grep", tree: "basic", outside: outsideTree, deny: "external_directory", input: { pattern: "needle", path: "<OUT>" } })
add({ name: "grep denied", tool: "grep", tree: "basic", deny: "grep", input: { pattern: "needle" } })
add({ name: "grep denied with include", tool: "grep", tree: "basic", deny: "grep", input: { pattern: "needle", include: "*.ts" } })

// ---------------------------------------------------------------------------------------------------------------

const definitions = await describe()
const results: unknown[] = []
for (const item of cases) results.push(await runCase(item))

const trim = (value: Record<string, Bytes>) =>
  Object.fromEntries(Object.entries(value).map(([name, bytes]) => [name, "text" in bytes ? { text: bytes.text } : bytes]))

/**
 * A string that JavaScript holds with a lone surrogate cannot be stored as UTF-8 or read by a Rust string. Such a
 * half is written as U+FFFD, which is what a UTF-8 encoder writes for it; no other text is changed.
 */
const replaceLoneSurrogates = (json: string) =>
  json
    .replace(/\\u(d[89ab][0-9a-f]{2})(?!\\u(d[c-f][0-9a-f]{2}))/gi, "\\ufffd")
    .replace(/(?<!\\ud[89ab][0-9a-f]{2})\\u(d[c-f][0-9a-f]{2})/gi, "\\ufffd")

const output = { definitions, trees: Object.fromEntries(Object.entries(trees).map(([name, files]) => [name, trim(files)])), outside: trim(outsideTree), cases: results }
fs.writeFileSync(path.join(here, "search-cases.json"), replaceLoneSurrogates(JSON.stringify(output, null, 1)) + "\n")
console.log(JSON.stringify({ searchCases: results.length }))
