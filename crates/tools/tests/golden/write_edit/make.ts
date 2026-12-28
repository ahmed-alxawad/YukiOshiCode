/**
 * Golden cases for the write and edit tools and for the diff helper. Every expected value is produced by running
 * the real TypeScript code (packages/core) on temporary folders; nothing here is typed in by hand. The data is
 * made up, and the temporary folders appear in the output only as the placeholders <TMP> and <OUT>.
 *
 * Run from the tools crate of the TypeScript worktree, with a temporary folder holding links from the package
 * names to the packages (outside the repository):
 *   export TMPDIR=<temp folder>
 *   NODE_PATH=<temp folder>/golden-modules:<worktree>/packages/core/node_modules bun crates/tools/tests/golden/write_edit/make.ts
 */
// Moves HOME, XDG and the database into temporary folders; must load before anything else.
import "../../../../../packages/core/test/preload.ts"
import fs from "node:fs"
import path from "node:path"
import { Effect, Layer } from "../../../../../packages/core/node_modules/effect/dist/index.js"
import { AppNodeBuilder } from "../../../../../packages/core/src/effect/app-node-builder.ts"
import { LayerNode } from "../../../../../packages/util/src/effect/layer-node.ts"
import { makeLocationNode } from "../../../../../packages/util/src/effect/app-node.ts"
import { Environment } from "../../../../../packages/core/src/environment/index.ts"
import { FileMutation } from "../../../../../packages/core/src/file-mutation.ts"
import { FileWrite } from "../../../../../packages/core/src/file-write.ts"
import { Config } from "../../../../../packages/core/src/config.ts"
import { Flag } from "../../../../../packages/core/src/flag.ts"
import { LSP } from "../../../../../packages/core/src/lsp.ts"
import { Formatter } from "../../../../../packages/core/src/formatter.ts"
import { Location } from "../../../../../packages/core/src/location.ts"
import { FileAccess } from "../../../../../packages/core/src/file-access.ts"
import { Permission } from "../../../../../packages/core/src/permission.ts"
import { AbsolutePath } from "../../../../../packages/core/src/schema.ts"
import { Session } from "../../../../../packages/core/src/session.ts"
import { Tool } from "../../../../../packages/core/src/tool.ts"
import { EditTool } from "../../../../../packages/core/src/tool/plugin/edit.ts"
import { WriteTool } from "../../../../../packages/core/src/tool/plugin/write.ts"
import { fileDiff } from "../../../../../packages/core/src/tool/plugin/file-diff.ts"
import { toolDefinitions, executeTool, registerToolPlugin, toolIdentity, lspStandIn } from "../../../../../packages/core/test/lib/tool"
import { permissionLayer } from "../../../../../packages/core/test/lib/permission"
import { transformEnvironmentFiles } from "../../../../../packages/core/test/fixture/environment"
import { location } from "../../../../../packages/core/test/fixture/location"
import { tmpdir } from "../../../../../packages/core/test/fixture/tmpdir"

const here = path.dirname(new URL(import.meta.url).pathname)
const sessionID = Session.ID.make("ses_golden_write_edit")

type Bytes = { text: string } | { base64: string } | { dir: true }

type Mutation =
  | { kind: "write"; path: string; text: string }
  | { kind: "delete"; path: string }
  | { kind: "symlink"; path: string; target: string }

type Format = "none" | "upper" | "strip-bom" | "add-bom" | "modify-false" | "trim-trailing"

interface Case {
  name: string
  tool: "write" | "edit"
  files?: Record<string, Bytes>
  outside?: Record<string, Bytes>
  links?: Record<string, string>
  input: Record<string, unknown>
  format?: Format
  readAllowed?: boolean
  deny?: string
  onAsk?: { action: string; mutate: Mutation }
}

const formatters: Record<Format, (file: string) => boolean> = {
  none: () => false,
  upper: (file) => {
    fs.writeFileSync(file, fs.readFileSync(file, "utf8").toUpperCase())
    return true
  },
  "strip-bom": (file) => {
    fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace(/^\uFEFF/, ""))
    return true
  },
  "add-bom": (file) => {
    fs.writeFileSync(file, "\uFEFF\uFEFF" + fs.readFileSync(file, "utf8").replace(/^\uFEFF+/, ""))
    return true
  },
  "modify-false": (file) => {
    fs.writeFileSync(file, "formatted-on-fail\n")
    return false
  },
  "trim-trailing": (file) => {
    fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace(/[ \t]+$/gm, ""))
    return true
  },
}

const bytesOf = (value: Bytes): Buffer | undefined =>
  "text" in value ? Buffer.from(value.text, "utf8") : "base64" in value ? Buffer.from(value.base64, "base64") : undefined

/** Replaces the placeholders with the real temporary folders. */
const expand = (value: string, tmp: string, out: string) => value.replaceAll("<TMP>", tmp).replaceAll("<OUT>", out)

/** Replaces the real temporary folders with the placeholders. */
const collapse = (value: string, tmp: string, out: string) => value.replaceAll(tmp, "<TMP>").replaceAll(out, "<OUT>")

const writeSetup = (root: string, files: Record<string, Bytes> | undefined) => {
  for (const [name, value] of Object.entries(files ?? {})) {
    const target = path.join(root, name)
    if ("dir" in value) {
      fs.mkdirSync(target, { recursive: true })
      continue
    }
    fs.mkdirSync(path.dirname(target), { recursive: true })
    fs.writeFileSync(target, bytesOf(value)!)
  }
}

const applyMutation = (mutation: Mutation, tmp: string, out: string) => {
  const target = expand(mutation.path, tmp, out)
  if (mutation.kind === "write") fs.writeFileSync(target, mutation.text)
  else if (mutation.kind === "delete") fs.rmSync(target)
  else {
    fs.rmSync(target)
    fs.symlinkSync(expand(mutation.target, tmp, out), target)
  }
}

/** The file tree under a folder: regular files as base64, folders, and links with their targets. */
const snapshot = (root: string, label: string, tmp: string, out: string) => {
  const tree: Record<string, unknown> = {}
  const walk = (directory: string) => {
    for (const name of fs.readdirSync(directory).sort()) {
      const full = path.join(directory, name)
      const relative = `${label}/${path.relative(root, full).split(path.sep).join("/")}`
      const stat = fs.lstatSync(full)
      if (stat.isSymbolicLink()) tree[relative] = { link: collapse(fs.readlinkSync(full), tmp, out) }
      else if (stat.isDirectory()) {
        tree[relative] = { dir: true }
        walk(full)
      } else tree[relative] = { base64: fs.readFileSync(full).toString("base64") }
    }
  }
  walk(root)
  return tree
}

const fixtureNodes = [
  Tool.node,
  FileWrite.node,
  FileMutation.node,
  Environment.node,
  Location.node,
  Permission.node,
  Config.node,
  Flag.node,
  LSP.node,
]

const editNode = makeLocationNode({
  name: "golden/edit-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(EditTool.Plugin)),
  deps: fixtureNodes,
})

const writeNode = makeLocationNode({
  name: "golden/write-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(WriteTool.Plugin)),
  deps: fixtureNodes,
})

/** Runs one tool call on the real tool, the way the tool tests do, and returns what the model and the user see. */
const runCase = async (item: Case) => {
  const tmp = await tmpdir("yukioshi-golden-")
  const out = await tmpdir("yukioshi-golden-out-")
  try {
    writeSetup(tmp.path, item.files)
    writeSetup(out.path, item.outside)
    for (const [link, target] of Object.entries(item.links ?? {})) {
      fs.symlinkSync(expand(target, tmp.path, out.path), path.join(tmp.path, link))
    }
    const asks: Array<Record<string, unknown>> = []
    const formatMode = item.format ?? "none"
    const permission = permissionLayer({
      allows: (input) => Effect.succeed(input.action === "read" && (item.readAllowed ?? true)),
      assert: (input) =>
        Effect.sync(() => {
          asks.push({
            action: input.action,
            resources: input.resources,
            save: input.save,
            metadata: input.metadata ?? null,
          })
          if (item.onAsk && item.onAsk.action === input.action) applyMutation(item.onAsk.mutate, tmp.path, out.path)
        }).pipe(
          Effect.andThen(
            input.action === item.deny
              ? Effect.fail(new Permission.BlockedError({ rules: [], permission: input.action, resources: input.resources }))
              : Effect.void,
          ),
        ),
    })
    const formatter = Layer.mock(Formatter.Service, {
      file: (target) => Effect.sync(() => formatters[formatMode](target.absolute)),
    })
    const activeLocation = Layer.succeed(
      Location.Service,
      Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })),
    )
    const input = JSON.parse(expand(JSON.stringify(item.input), tmp.path, out.path))
    const node = item.tool === "edit" ? editNode : writeNode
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
        AppNodeBuilder.build(LayerNode.group([Tool.node, FileAccess.node, FileMutation.node, node]), [
          Environment.node.replace(transformEnvironmentFiles()),
          Location.node.replace(activeLocation),
          Formatter.node.replace(formatter),
          LSP.node.replace(lspStandIn),
          Permission.node.replace(permission),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    )
    const result = await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
    const expect = {
      status: result.status,
      output: result.status === "completed" ? (result.output ?? null) : null,
      metadata: result.status === "completed" ? (result.metadata ?? null) : null,
      error: result.status === "error" ? { type: result.error.type, message: result.error.message } : null,
      asks,
      files: {
        ...snapshot(tmp.path, "<TMP>", tmp.path, out.path),
        ...snapshot(out.path, "<OUT>", tmp.path, out.path),
      },
    }
    const text = collapse(JSON.stringify(expect), tmp.path, out.path)
    const setup = {
      files: item.files ?? {},
      outside: item.outside ?? {},
      links: item.links ?? {},
      format: item.format ?? "none",
      readAllowed: item.readAllowed ?? true,
      deny: item.deny ?? null,
      onAsk: item.onAsk ?? null,
    }
    return { name: item.name, tool: item.tool, input: item.input, setup, ...JSON.parse(text) }
  } finally {
    await tmp[Symbol.asyncDispose]()
    await out[Symbol.asyncDispose]()
  }
}

/** The definitions the registry gives the model for each tool. */
const describe = async (tool: "write" | "edit") => {
  const tmp = await tmpdir("yukioshi-golden-")
  try {
    const node = tool === "edit" ? editNode : writeNode
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      const definitions = yield* toolDefinitions(registry)
      return definitions.find((definition) => definition.name === tool)
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, FileAccess.node, FileMutation.node, node]), [
          Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })))),
          LSP.node.replace(lspStandIn),
          Permission.node.replace(permissionLayer()),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    )
    return await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
  } finally {
    await tmp[Symbol.asyncDispose]()
  }
}

// ---------------------------------------------------------------------------------------------------------------
// The cases. Base texts cover line endings, the byte order mark, typography, trailing white space and invalid UTF-8.

const bases: Record<string, Bytes> = {
  lf: { text: "alpha\nbeta\ngamma\n" },
  crlf: { text: "alpha\r\nbeta\r\ngamma\r\n" },
  mixed: { text: "alpha\r\nbeta\ngamma\r\ndelta\n" },
  bom: { text: "\uFEFFalpha\nbeta\n" },
  bomcrlf: { text: "\uFEFFalpha\r\nbeta\r\n" },
  typo: { text: "say \u201chi\u201d \u2014 ok\u00a0now\nnext \u2013 line\n" },
  trailing: { text: "one  \ntwo\t\nthree\n" },
  repeated: { text: "same same same\n" },
  code: { text: "function run() {\n  return 1\n}\n" },
  nonl: { text: "tail without newline" },
  empty: { text: "" },
  blankcrlf: { text: "\r\n\r\n" },
  lonecr: { text: "left\rright\n" },
  latin1: { base64: Buffer.from("// Jos\xe9\nint MAX = 10;\n", "latin1").toString("base64") },
}

const edits: Array<Record<string, unknown>> = [
  { path: "f.txt", oldString: "beta", newString: "BETA" },
  { path: "f.txt", oldString: "alpha\nbeta", newString: "A\nB" },
  { path: "f.txt", oldString: "beta\ngamma", newString: "x" },
  { path: "f.txt", oldString: "beta\n", newString: "beta\r\nnew\n" },
  { path: "f.txt", oldString: "\r", newString: "", replaceAll: true },
  { path: "f.txt", oldString: "\r\n", newString: "\n", replaceAll: true },
  { path: "f.txt", oldString: "\n", newString: "\r\n", replaceAll: true },
  { path: "f.txt", oldString: "gamma", newString: "gamma\ndelta" },
  { path: "f.txt", oldString: "same", newString: "other", replaceAll: true },
  { path: "f.txt", oldString: "same", newString: "other" },
  { path: "f.txt", oldString: "missing text", newString: "x" },
  { path: "f.txt", oldString: "", newString: "x" },
  { path: "f.txt", oldString: "x", newString: "x" },
  { path: "f.txt", oldString: "'hi'", newString: "ok" },
  { path: "f.txt", oldString: 'say "hi" - ok now', newString: "HELLO" },
  { path: "f.txt", oldString: "return 1", newString: "return 2" },
  { path: "f.txt", oldString: "  return 1\n}", newString: "  return 3\n}" },
  { path: "f.txt", oldString: "one\ntwo", newString: "ONE\nTWO" },
  { path: "f.txt", oldString: "three", newString: "THREE" },
  { path: "f.txt", oldString: "alpha\r\nbeta", newString: "a\r\nb" },
  { path: "f.txt", oldString: "tail", newString: "TAIL" },
  { path: "f.txt", oldString: "left\nright", newString: "L\nR" },
  { path: "f.txt", oldString: "left\rright", newString: "x" },
  { path: "f.txt", oldString: "alpha", newString: "alpha\u0000x" },
  { path: "f.txt", oldString: "gamma\nalpha", newString: "G\nA" },
  { path: "f.txt", oldString: "alpha\n", newString: "ALPHA\n" },
]

const contents = [
  "new file\n",
  "",
  "a\r\nb\r\n",
  "\uFEFFbom text\n",
  "tab\tend  \n",
  "no newline",
  "\u201cquoted\u201d \u2014 dash\n",
  "x".repeat(300) + "\n",
]

const cases: Case[] = []

Object.entries(bases).forEach(([baseName, base]) => {
  edits.forEach((input, index) => {
    cases.push({ name: `edit/${baseName}/${index}`, tool: "edit", files: { "f.txt": base }, input })
  })
})

Object.entries(bases).forEach(([baseName, base]) => {
  contents.forEach((content, index) => {
    cases.push({
      name: `write/${baseName}/${index}`,
      tool: "write",
      files: { "f.txt": base },
      input: { path: "f.txt", content },
    })
  })
})

contents.forEach((content, index) => {
  cases.push({ name: `write/new-deep/${index}`, tool: "write", input: { path: "deep/er/new.txt", content } })
  cases.push({ name: `write/new-absolute/${index}`, tool: "write", input: { path: "<TMP>/abs/new.txt", content } })
})

const formats: Format[] = ["upper", "strip-bom", "add-bom", "modify-false", "trim-trailing"]
for (const baseName of ["lf", "crlf", "mixed", "bom", "trailing"]) {
  for (const format of formats) {
    cases.push({
      name: `edit-format/${baseName}/${format}`,
      tool: "edit",
      files: { "f.txt": bases[baseName] },
      format,
      input: { path: "f.txt", oldString: "beta", newString: "BETA" },
    })
    cases.push({
      name: `write-format/${baseName}/${format}`,
      tool: "write",
      files: { "f.txt": bases[baseName] },
      format,
      input: { path: "f.txt", content: "fresh\nvalue\n" },
    })
  }
}

// Folders, outside files, links, refusals, missing files and changes made while a question is open.
cases.push({ name: "edit/missing-file", tool: "edit", input: { path: "missing.ts", oldString: "a", newString: "b" } })
cases.push({ name: "edit/directory", tool: "edit", files: { src: { dir: true } }, input: { path: "src", oldString: "a", newString: "b" } })
cases.push({ name: "write/directory", tool: "write", files: { src: { dir: true } }, input: { path: "src", content: "x" } })
cases.push({ name: "edit/read-denied-miss", tool: "edit", files: { "f.txt": bases.lf }, readAllowed: false, input: { path: "f.txt", oldString: "beta2", newString: "x" } })
cases.push({ name: "edit/read-allowed-miss", tool: "edit", files: { "f.txt": bases.lf }, input: { path: "f.txt", oldString: "bet\n", newString: "x" } })
cases.push({
  name: "edit/already-applied-hint",
  tool: "edit",
  files: { "f.txt": { text: "const value = a()\nreturn value + 1\n" } },
  input: { path: "f.txt", oldString: "const value = b()", newString: "const value = a()\nreturn value + 1" },
})
cases.push({
  name: "edit/closest-lines-hint",
  tool: "edit",
  files: { "f.txt": { text: "import { a } from './a'\n\nexport function run() {\n  const value = a()\n  return value + 1\n}\n" } },
  input: { path: "f.txt", oldString: "export function run() {\n\tconst value = a()\n\treturn value + 2\n}", newString: "x" },
})
cases.push({
  name: "edit/long-hint-line",
  tool: "edit",
  files: { "f.txt": { text: "start " + "w".repeat(260) + " end\nnext line\n" } },
  input: { path: "f.txt", oldString: "start " + "w".repeat(260) + " END\nnext line", newString: "x" },
})
cases.push({
  name: "edit/hint-astral-cut",
  tool: "edit",
  files: { "f.txt": { text: "a" + "\u{1F600}".repeat(120) + "\nlast\n" } },
  input: { path: "f.txt", oldString: "a" + "\u{1F600}".repeat(120) + "\nlast X", newString: "x" },
})
cases.push({
  name: "edit/external-approved",
  tool: "edit",
  outside: { "ext.txt": { text: "before\n" } },
  input: { path: "<OUT>/ext.txt", oldString: "before", newString: "after" },
})
cases.push({
  name: "write/external-approved",
  tool: "write",
  outside: { "ext.txt": { text: "before\n" } },
  input: { path: "<OUT>/ext.txt", content: "after\n" },
})
cases.push({
  name: "write/external-new-folder",
  tool: "write",
  input: { path: "<OUT>/made/deeper/new.txt", content: "made\n" },
})
cases.push({
  name: "edit/external-denied",
  tool: "edit",
  outside: { "ext.txt": { text: "before\n" } },
  deny: "external_directory",
  input: { path: "<OUT>/ext.txt", oldString: "before", newString: "after" },
})
cases.push({
  name: "edit/edit-denied",
  tool: "edit",
  outside: { "ext.txt": { text: "before\n" } },
  deny: "edit",
  input: { path: "<OUT>/ext.txt", oldString: "before", newString: "after" },
})
cases.push({
  name: "edit/edit-denied-in-project",
  tool: "edit",
  files: { "f.txt": { text: "secret content" } },
  deny: "edit",
  input: { path: "f.txt", oldString: "not present", newString: "x" },
})
cases.push({
  name: "write/external-denied",
  tool: "write",
  deny: "external_directory",
  input: { path: "<OUT>/blocked.txt", content: "blocked" },
})
cases.push({
  name: "write/edit-denied",
  tool: "write",
  files: { "f.txt": bases.lf },
  deny: "edit",
  input: { path: "f.txt", content: "blocked" },
})
cases.push({
  name: "edit/symlink-to-outside",
  tool: "edit",
  outside: { "ext.txt": { text: "before" } },
  links: { "link.txt": "<OUT>/ext.txt" },
  input: { path: "link.txt", oldString: "before", newString: "after" },
})
cases.push({
  name: "write/symlink-to-outside",
  tool: "write",
  outside: { "ext.txt": { text: "before" } },
  links: { "link.txt": "<OUT>/ext.txt" },
  input: { path: "link.txt", content: "after" },
})
cases.push({
  name: "edit/symlink-inside",
  tool: "edit",
  files: { "f.txt": bases.lf },
  links: { "alias.txt": "<TMP>/f.txt" },
  input: { path: "alias.txt", oldString: "beta", newString: "BETA" },
})
cases.push({
  name: "write/symlink-inside",
  tool: "write",
  files: { "f.txt": bases.lf },
  links: { "alias.txt": "<TMP>/f.txt" },
  input: { path: "alias.txt", content: "via link\n" },
})
cases.push({
  name: "edit/changed-while-asked",
  tool: "edit",
  files: { "f.txt": bases.lf },
  onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/f.txt", text: "newer\n" } },
  input: { path: "f.txt", oldString: "beta", newString: "BETA" },
})
cases.push({
  name: "edit/deleted-while-asked",
  tool: "edit",
  files: { "f.txt": bases.lf },
  onAsk: { action: "edit", mutate: { kind: "delete", path: "<TMP>/f.txt" } },
  input: { path: "f.txt", oldString: "beta", newString: "BETA" },
})
cases.push({
  name: "edit/link-swapped-while-asked",
  tool: "edit",
  files: { "first.txt": { text: "before\n" }, "other.txt": { text: "before\n" } },
  links: { "linked.txt": "<TMP>/first.txt" },
  onAsk: { action: "edit", mutate: { kind: "symlink", path: "<TMP>/linked.txt", target: "<TMP>/other.txt" } },
  input: { path: "linked.txt", oldString: "before", newString: "after" },
})
cases.push({
  name: "write/changed-while-asked",
  tool: "write",
  files: { "f.txt": bases.lf },
  onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/f.txt", text: "newer" } },
  input: { path: "f.txt", content: "after" },
})
cases.push({
  name: "write/created-while-asked",
  tool: "write",
  onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/fresh.txt", text: "other" } },
  input: { path: "fresh.txt", content: "after" },
})
cases.push({
  name: "write/deleted-while-asked",
  tool: "write",
  files: { "f.txt": { text: "before" } },
  onAsk: { action: "edit", mutate: { kind: "delete", path: "<TMP>/f.txt" } },
  input: { path: "f.txt", content: "after" },
})
cases.push({
  name: "write/replaces-secret-free-existing",
  tool: "write",
  files: { "f.txt": { text: "\uFEFF\uFEFFtwo boms\n" } },
  input: { path: "f.txt", content: "\uFEFF\uFEFFx" },
})

// Tool definitions as the registry gives them to the model.
const definitions = {
  write: await describe("write"),
  edit: await describe("edit"),
}

const results: unknown[] = []
for (const item of cases) results.push(await runCase(item))

// The diff helper, for pairs of texts that cover endings, missing newlines, hunks and the empty sides.
const texts = [
  "",
  "\n",
  "\n\n",
  "a",
  "a\n",
  "a\nb",
  "a\nb\n",
  "a\r\nb\r\n",
  "a\r\nb",
  "\r",
  "a\r",
  " \n+\n-x\n\\ No newline at end of file\n",
  "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
  "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\nNINE\nten",
]
const generated = Array.from({ length: 40 }, (_, seed) => {
  let state = seed + 1
  const next = () => (state = (state * 1103515245 + 12345) % 2147483648)
  const lines = Array.from({ length: next() % 30 }, (_, index) =>
    next() % 4 === 0 ? `changed ${next() % 5}` : `line ${index}`,
  )
  return lines.join("\n") + (next() % 2 === 0 ? "\n" : "")
})
const allTexts = [...texts, ...generated]
const diffCases: unknown[] = []
for (const before of texts) {
  for (const after of texts) diffCases.push({ before, after, status: "modified", expect: fileDiff("src/a.ts", before, after, "modified") })
}
for (let index = 0; index < generated.length; index++) {
  for (const after of [generated[index], generated[(index + 1) % generated.length], generated[(index + 7) % generated.length]]) {
    diffCases.push({ before: generated[index], after, status: "modified", expect: fileDiff("src/a.ts", generated[index], after, "modified") })
  }
}
diffCases.push({ before: "", after: "x\ny\n", status: "added", expect: fileDiff("src/new.ts", "", "x\ny\n", "added") })
diffCases.push({ before: "gone\nlines\n", after: "", status: "modified", expect: fileDiff("src/gone.ts", "gone\nlines\n", "", "modified") })
void allTexts

const longBefore = Array.from({ length: 60 }, (_, index) => `row ${index}`).join("\n") + "\n"
const longAfter = longBefore.replace("row 30\n", "row thirty\n").replace("row 31\n", "row thirty-one\n")
diffCases.push({ before: longBefore, after: longAfter, status: "modified", expect: fileDiff("src/long.ts", longBefore, longAfter, "modified") })

/**
 * A string that JavaScript holds with a lone surrogate cannot be stored as UTF-8 or read by a Rust string. Such a
 * half is written as U+FFFD, which is what a UTF-8 encoder writes for it; no other text is changed.
 */
const replaceLoneSurrogates = (json: string) =>
  json
    .replace(/\\u(d[89ab][0-9a-f]{2})(?!\\u(d[c-f][0-9a-f]{2}))/gi, "\\ufffd")
    .replace(/(?<!\\ud[89ab][0-9a-f]{2})\\u(d[c-f][0-9a-f]{2})/gi, "\\ufffd")

fs.writeFileSync(path.join(here, "tool-cases.json"), replaceLoneSurrogates(JSON.stringify({ definitions, cases: results }, null, 1)) + "\n")
fs.writeFileSync(path.join(here, "diff-cases.json"), JSON.stringify(diffCases, null, 1) + "\n")
console.log(JSON.stringify({ toolCases: results.length, diffCases: diffCases.length }))
