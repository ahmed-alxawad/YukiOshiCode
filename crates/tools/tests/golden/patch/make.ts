/**
 * Golden cases for the patch tool. Every expected value is produced by running the real TypeScript tool
 * (packages/core) on temporary folders; nothing here is typed in by hand. The data is made up, and the temporary
 * folders appear in the output only as the placeholders <TMP> and <OUT>.
 *
 * Run from the tools crate of the worktree, with the Bun binary on PATH and a temporary folder for Bun:
 *   export TMPDIR=<temp folder>
 *   bun crates/tools/tests/golden/patch/make.ts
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
import { FileAccess } from "../../../../../packages/core/src/file-access.ts"
import { FileMutation } from "../../../../../packages/core/src/file-mutation.ts"
import { FileWrite } from "../../../../../packages/core/src/file-write.ts"
import { Config } from "../../../../../packages/core/src/config.ts"
import { Flag } from "../../../../../packages/core/src/flag.ts"
import { LSP } from "../../../../../packages/core/src/lsp.ts"
import { Formatter } from "../../../../../packages/core/src/formatter.ts"
import { Location } from "../../../../../packages/core/src/location.ts"
import { Permission } from "../../../../../packages/core/src/permission.ts"
import { AbsolutePath } from "../../../../../packages/core/src/schema.ts"
import { Session } from "../../../../../packages/core/src/session.ts"
import { Tool } from "../../../../../packages/core/src/tool.ts"
import { PatchTool } from "../../../../../packages/core/src/tool/plugin/patch.ts"
import { toolDefinitions, executeTool, registerToolPlugin, toolIdentity, lspStandIn } from "../../../../../packages/core/test/lib/tool"
import { permissionLayer } from "../../../../../packages/core/test/lib/permission"
import { transformEnvironmentFiles } from "../../../../../packages/core/test/fixture/environment"
import { location } from "../../../../../packages/core/test/fixture/location"
import { tmpdir } from "../../../../../packages/core/test/fixture/tmpdir"

const here = path.dirname(new URL(import.meta.url).pathname)
const sessionID = Session.ID.make("ses_golden_patch")

type Bytes = { text: string } | { base64: string } | { dir: true } | { link: string }

type Mutation =
  | { kind: "write"; path: string; text: string }
  | { kind: "delete"; path: string }
  | { kind: "symlink"; path: string; target: string }

type Format = "none" | "upper" | "strip-bom" | "add-bom" | "trim-trailing"

interface Case {
  name: string
  files?: Record<string, Bytes>
  outside?: Record<string, Bytes>
  links?: Record<string, string>
  patch: string
  format?: Format
  deny?: string
  onAsk?: { action: string; mutate: Mutation }
  onWrite?: { when: string; mutate: Mutation }
  failWrite?: string
  failRemove?: string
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
  "trim-trailing": (file) => {
    fs.writeFileSync(file, fs.readFileSync(file, "utf8").replace(/[ \t]+$/gm, ""))
    return true
  },
}

const bytesOf = (value: Bytes): Buffer | undefined =>
  "text" in value ? Buffer.from(value.text, "utf8") : "base64" in value ? Buffer.from(value.base64, "base64") : undefined

const expand = (value: string, tmp: string, out: string) => value.replaceAll("<TMP>", tmp).replaceAll("<OUT>", out)
const collapse = (value: string, tmp: string, out: string) => value.replaceAll(tmp, "<TMP>").replaceAll(out, "<OUT>")

const writeSetup = (root: string, files: Record<string, Bytes> | undefined) => {
  for (const [name, value] of Object.entries(files ?? {})) {
    const target = path.join(root, name)
    if ("dir" in value) {
      fs.mkdirSync(target, { recursive: true })
      continue
    }
    fs.mkdirSync(path.dirname(target), { recursive: true })
    if ("link" in value) fs.symlinkSync(value.link, target)
    else fs.writeFileSync(target, bytesOf(value)!)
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
  FileAccess.node,
  FileWrite.node,
  FileMutation.node,
  Environment.node,
  Formatter.node,
  Location.node,
  Permission.node,
  Config.node,
  Flag.node,
  LSP.node,
]

const patchNode = makeLocationNode({
  name: "golden/patch-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(PatchTool.Plugin)),
  deps: fixtureNodes,
})

const failure = (name: string) => new Environment.Failed({ path: name, cause: new Error(`forced ${name} failure`) })

/** Runs one patch call on the real tool and returns what the model and the user see, with the files afterwards. */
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
      allows: () => Effect.succeed(false),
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
    const files = transformEnvironmentFiles((current) => ({
      write: (target, content) => {
        const name = path.basename(target)
        if (item.failWrite === name) return Effect.fail(failure("write"))
        if (item.onWrite && item.onWrite.when === name) {
          return Effect.sync(() => applyMutation(item.onWrite!.mutate, tmp.path, out.path)).pipe(
            Effect.andThen(current.write(target, content)),
          )
        }
        return current.write(target, content)
      },
      remove: (target) => {
        if (item.failRemove === path.basename(target)) return Effect.fail(failure("remove"))
        return current.remove(target)
      },
    }))
    const formatter = Layer.mock(Formatter.Service, {
      file: (target) => Effect.sync(() => formatters[formatMode](target.absolute)),
    })
    const activeLocation = Layer.succeed(
      Location.Service,
      Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })),
    )
    const input = JSON.parse(expand(JSON.stringify({ patchText: item.patch }), tmp.path, out.path))
    const call = {
      sessionID,
      ...toolIdentity,
      call: { type: "tool-call" as const, id: "call-golden", name: "patch", input },
    }
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      return yield* executeTool(registry, call)
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, FileAccess.node, FileMutation.node, patchNode]), [
          Environment.node.replace(files),
          Location.node.replace(activeLocation),
          Formatter.node.replace(formatter),
          LSP.node.replace(lspStandIn),
          Permission.node.replace(permission),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    )
    const result = await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
    const expected = {
      status: result.status,
      output: result.status === "completed" ? (result.content?.[0]?.type === "text" ? result.content[0].text : null) : null,
      metadata: result.status === "completed" ? (result.metadata ?? null) : null,
      error: result.status === "error" ? { type: result.error.type, message: result.error.message } : null,
      asks,
      files: {
        ...snapshot(tmp.path, "<TMP>", tmp.path, out.path),
        ...snapshot(out.path, "<OUT>", tmp.path, out.path),
      },
    }
    const text = collapse(JSON.stringify(expected), tmp.path, out.path)
    const setup = {
      files: item.files ?? {},
      outside: item.outside ?? {},
      links: item.links ?? {},
      format: item.format ?? "none",
      deny: item.deny ?? null,
      onAsk: item.onAsk ?? null,
      onWrite: item.onWrite ?? null,
      failWrite: item.failWrite ?? null,
      failRemove: item.failRemove ?? null,
    }
    return { name: item.name, patch: item.patch, setup, ...JSON.parse(text) }
  } finally {
    await tmp[Symbol.asyncDispose]()
    await out[Symbol.asyncDispose]()
  }
}

/** The definition the registry gives the model for the patch tool. */
const describePatch = async () => {
  const tmp = await tmpdir("yukioshi-golden-")
  try {
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      const definitions = yield* toolDefinitions(registry)
      return definitions.find((definition) => definition.name === "patch")
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, FileAccess.node, FileMutation.node, patchNode]), [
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
// The cases. Base texts cover line endings, the byte order mark, typography, indentation and invalid UTF-8.

const p = (...lines: string[]) => lines.join("\n")
const envelope = (...body: string[]) => p("*** Begin Patch", ...body, "*** End Patch")

const latin1 = Buffer.from("// Jos\xe9\nint MAX = 10;\n", "latin1").toString("base64")
const bases: Record<string, Bytes> = {
  "a.txt": { text: "one\ntwo\nthree\n" },
  "crlf.txt": { text: "alpha\r\nbeta\r\ngamma\r\n" },
  "mixed.txt": { text: "l1\r\nl2\nl3\r\n" },
  "bom.txt": { text: "\uFEFFfirst\nsecond\n" },
  "bomcrlf.txt": { text: "\uFEFFalpha\r\nbeta\r\n" },
  "u.txt": { text: "caf\u00e9 \u00fcn\u00efcode \u2713\n\u65e5\u672c\u8a9e\n\u{1F600} emoji line\n" },
  "nonl.txt": { text: "tail without newline" },
  "empty.txt": { text: "" },
  "latin.txt": { base64: latin1 },
  "ws.txt": { text: "  indented one  \n\tTabbed\t\nend  \n" },
  "quotes.txt": { text: "say \u201chi\u201d \u2014 ok\nnext \u2013 line\n" },
  "code.ts": { text: "function run() {\n  return 1\n}\n\nfunction other() {\n  return 2\n}\n" },
  "dup.txt": { text: "same\nx\nsame\ny\nsame\n" },
  "blank.txt": { text: "\r\n\r\n" },
  "long.txt": { text: Array.from({ length: 200 }, (_, index) => `row ${index}`).join("\n") + "\n" },
}

const cases: Case[] = []
const add = (name: string, patch: string, extra: Partial<Case> = {}) => {
  cases.push({ name, patch, ...extra })
}
const withFiles = (names: string[]) => Object.fromEntries(names.map((name) => [name, bases[name]!]))

// Parse errors, boundaries, headers and malformed input. None of these may touch a file.
add("parse/empty", "")
add("parse/spaces-only", "   ")
add("parse/no-begin", "invalid patch")
add("parse/no-end", p("*** Begin Patch", "*** Add File: foo", "+hello"))
add("parse/end-first", p("*** End Patch", "*** Begin Patch"))
add("parse/begin-only", "*** Begin Patch\n*** End Patch")
add("parse/padded-empty", " *** Begin Patch \n *** End Patch ")
add("parse/heredoc-empty", "<<EOF\n*** Begin Patch\n*** End Patch\nEOF")
add("parse/env-id-only", "*** Begin Patch\n*** Environment ID: remote\n*** End Patch")
add("parse/env-id-then-add", envelope("*** Environment ID: remote", "*** Add File: env.txt", "+hi"))
add("parse/env-id-late", envelope("*** Add File: env2.txt", "+hi", "*** Environment ID: remote"))
add("parse/heredoc-add", "cat <<'EOF'\n" + envelope("*** Add File: heredoc.txt", "+heredoc") + "\nEOF")
add("parse/heredoc-double", '<<"PATCH"\n' + envelope("*** Add File: heredoc2.txt", "+two") + "\nPATCH")
add("parse/heredoc-mismatch", "<<'EOF'\n" + envelope("*** Add File: nope.txt", "+x") + "\nPATCH")
add("parse/heredoc-no-newline", "<<EOF " + envelope("*** Add File: nope2.txt", "+x") + "\nEOF")
add("parse/crlf-add", "*** Begin Patch\r\n*** Add File: crlf-new.txt\r\n+one\r\n+two\r\n*** End Patch\r\n")
add("parse/cr-only", "*** Begin Patch\r*** Add File: cr.txt\r+x\r*** End Patch")
add("parse/bom-begin", "\uFEFF" + envelope("*** Add File: bom-begin.txt", "+x"))
add("parse/nbsp-around", "\u00a0*** Begin Patch\n*** End Patch")
add("parse/tab-indent-header", "*** Begin Patch\n\t*** Add File: tab.txt\n+x\n*** End Patch")
add("parse/unknown-header", envelope("*** Rename File: a.txt"))
add("parse/unknown-header-multibyte", envelope("*** Remove \u65e5\u672c\u8a9e"))
add("parse/blank-between-hunks", envelope("*** Add File: ba.txt", "+a", "", "*** Add File: bb.txt", "+b"))
add("parse/add-no-plus", envelope("*** Add File: nop.txt", "hello"))
add("parse/add-multibyte-junk", envelope("*** Add File: mj.txt", "+ok", "\u65e5\u672c\u8a9e line"))
add("parse/delete-body", envelope("*** Delete File: a.txt", "-one"))
add("parse/delete-star-line", envelope("*** Delete File: a.txt", "*** Weird"), { files: withFiles(["a.txt"]) })
add("parse/delete-then-boundary", envelope("*** Delete File: a.txt", "*** Add File: b.txt", "+b"), { files: withFiles(["a.txt"]) })
add("parse/move-empty", envelope("*** Update File: a.txt", "*** Move to: ", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/move-no-space", envelope("*** Update File: a.txt", "*** Move to:", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/update-empty", envelope("*** Update File: a.txt"), { files: withFiles(["a.txt"]) })
add("parse/update-empty-chunk", envelope("*** Update File: a.txt", "@@"), { files: withFiles(["a.txt"]) })
add("parse/update-empty-then-hunk", envelope("*** Update File: a.txt", "@@", "@@ next", "-one"), { files: withFiles(["a.txt"]) })
add("parse/update-bad-line", envelope("*** Update File: a.txt", "@@", "nope"), { files: withFiles(["a.txt"]) })
add("parse/update-bad-after-lines", envelope("*** Update File: a.txt", "@@", "-one", "nope"), { files: withFiles(["a.txt"]) })
add("parse/update-multibyte-junk", envelope("*** Update File: a.txt", "@@", "-one", "\u65e5\u672c"), { files: withFiles(["a.txt"]) })
add("parse/eof-garbage", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** End of File", "nope"), { files: withFiles(["a.txt"]) })
add("parse/eof-twice", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** End of File", "*** End of File"), { files: withFiles(["a.txt"]) })
add("parse/eof-empty-chunk", envelope("*** Update File: a.txt", "@@", "*** End of File"), { files: withFiles(["a.txt"]) })
add("parse/eof-without-chunk", envelope("*** Update File: a.txt", "*** End of File", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/eof-blank-then-hunk", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** End of File", "", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]) })
add("parse/implicit-chunk", envelope("*** Update File: a.txt", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/context-marker-text", envelope("*** Update File: a.txt", "@@ two", " two", "-three", "+THREE"), { files: withFiles(["a.txt"]) })
add("parse/context-marker-spaces", envelope("*** Update File: a.txt", "@@   ", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/multibyte-update-header", envelope("*** Update File: \u00e9.txt", "@@", "-x", "+y"), { files: { "\u00e9.txt": { text: "x\n" } } })
add("parse/update-missing-path", envelope("*** Update File:   ", "@@", "-x", "+y"))
add("parse/add-empty-path", envelope("*** Add File: ", "+x"))
add("parse/add-trailing-spaces-path", envelope("*** Add File: sp ace.txt  ", "+x"))
add("parse/add-unicode-path", envelope("*** Add File: \u65e5\u672c.txt", "+x"))
add("parse/update-plus-only-blank-line", envelope("*** Update File: a.txt", "@@", "+", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/update-blank-line-in-hunk", envelope("*** Update File: a.txt", "@@", "one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/update-tab-prefixed", envelope("*** Update File: a.txt", "@@", "\t-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("parse/long-garbage-line", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "x".repeat(400)), { files: withFiles(["a.txt"]) })

// Add.
add("add/simple", envelope("*** Add File: created.txt", "+created"))
add("add/nested-new", envelope("*** Add File: deep/er/new.txt", "+deep"))
add("add/final-empty-line", envelope("*** Add File: notes.md", "+# Title", "+", "*** Add File: blank.txt", "+"))
add("add/blank-only", envelope("*** Add File: only-blank.txt", "+"))
add("add/overwrite", envelope("*** Add File: a.txt", "+replacement"), { files: withFiles(["a.txt"]) })
add("add/over-directory", envelope("*** Add File: dir", "+x"), { files: { dir: { dir: true } } })
add("add/parent-is-file-after-delete", envelope("*** Delete File: parent", "*** Add File: parent/child.txt", "+after"), { files: { parent: { text: "before\n" } } })
add("add/bom-content", envelope("*** Add File: bomnew.txt", "+\uFEFFbom text", "+second"))
add("add/unicode-content", envelope("*** Add File: uni.txt", "+caf\u00e9 \u{1F600}", "+\u201cquoted\u201d \u2014 dash"))
add("add/tabs-and-trailing", envelope("*** Add File: tabs.txt", "+tab\tend  ", "+  indented"))
add("add/crlf-input-lines", "*** Begin Patch\r\n*** Add File: crlfin.txt\r\n+a\r\n+b\r\n*** End Patch")
add("add/long-line", envelope("*** Add File: long-line.txt", "+" + "x".repeat(300)))
add("add/many-lines", envelope("*** Add File: many.txt", ...Array.from({ length: 300 }, (_, index) => `+line ${index}`)))
add("add/external-approved", envelope("*** Add File: <OUT>/new-ext.txt", "+external"))
add("add/external-denied", envelope("*** Add File: <OUT>/blocked.txt", "+blocked"), { deny: "external_directory" })
add("add/edit-denied", envelope("*** Add File: denied.txt", "+x"), { deny: "edit" })
add("add/absolute-inside", envelope("*** Add File: <TMP>/abs/new.txt", "+abs"))
add("add/dotdot-inside", envelope("*** Add File: sub/../inside-rel.txt", "+rel"))
add("add/indented-block", envelope("*** Add File: indented.py", "+def f():", "+    return 1", "+    # keep", "+"), {})
add("add/nonempty-plus-content-utf8-bom-lines", envelope("*** Add File: bom2.txt", "+\uFEFF\uFEFFtwo"))
add("add/existing-with-bom", envelope("*** Add File: bom.txt", "+new text"), { files: withFiles(["bom.txt"]) })
add("add/existing-crlf", envelope("*** Add File: crlf.txt", "+replaced"), { files: withFiles(["crlf.txt"]) })
add("add/no-plus-marker-empty", envelope("*** Add File: e.txt"))

// Delete.
add("delete/simple", envelope("*** Delete File: a.txt"), { files: withFiles(["a.txt"]) })
add("delete/missing", envelope("*** Delete File: missing.txt"))
add("delete/directory", envelope("*** Delete File: dir"), { files: { dir: { dir: true } } })
add("delete/symlink-only", envelope("*** Delete File: link.txt"), { files: withFiles(["a.txt"]), links: { "link.txt": "<TMP>/a.txt" } })
add("delete/invalid-utf8", envelope("*** Delete File: latin.txt"), { files: withFiles(["latin.txt"]) })
add("delete/bom", envelope("*** Delete File: bom.txt"), { files: withFiles(["bom.txt"]) })
add("delete/external-denied", envelope("*** Delete File: <OUT>/gone.txt"), { outside: { "gone.txt": { text: "x\n" } }, deny: "external_directory" })
add("delete/external-approved", envelope("*** Delete File: <OUT>/gone2.txt"), { outside: { "gone2.txt": { text: "x\n" } } })
add("delete/edit-denied", envelope("*** Delete File: a.txt"), { files: withFiles(["a.txt"]), deny: "edit" })
add("delete/changed-while-asked", envelope("*** Delete File: a.txt"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/a.txt", text: "newer\n" } } })
add("delete/removed-while-asked", envelope("*** Delete File: a.txt"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "delete", path: "<TMP>/a.txt" } } })
add("delete/twice", envelope("*** Delete File: a.txt", "*** Delete File: a.txt"), { files: withFiles(["a.txt"]) })
add("delete/add-then-delete", envelope("*** Add File: tmp.txt", "+x", "*** Delete File: tmp.txt"))
add("delete/delete-then-add", envelope("*** Delete File: a.txt", "*** Add File: a.txt", "+fresh"), { files: withFiles(["a.txt"]) })
add("delete/update-then-delete", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** Delete File: a.txt"), { files: withFiles(["a.txt"]) })
add("delete/large-file", envelope("*** Delete File: long.txt"), { files: withFiles(["long.txt"]) })
add("delete/empty-file", envelope("*** Delete File: empty.txt"), { files: withFiles(["empty.txt"]) })
add("delete/nonl", envelope("*** Delete File: nonl.txt"), { files: withFiles(["nonl.txt"]) })

// Update.
add("update/simple", envelope("*** Update File: a.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]) })
add("update/multi-hunk", envelope("*** Update File: code.ts", "@@ function run() {", "-  return 1", "+  return 10", "@@ function other() {", "-  return 2", "+  return 20"), { files: withFiles(["code.ts"]) })
add("update/change-context", envelope("*** Update File: code.ts", "@@ function other() {", "-  return 2", "+  return 22"), { files: withFiles(["code.ts"]) })
add("update/context-missing", envelope("*** Update File: code.ts", "@@ nothere", "-  return 2", "+  return 22"), { files: withFiles(["code.ts"]) })
add("update/context-then-earlier", envelope("*** Update File: code.ts", "@@ function other() {", "-  return 1", "+  return 9"), { files: withFiles(["code.ts"]) })
add("update/eof-marker", envelope("*** Update File: a.txt", "@@", "-three", "+THREE", "*** End of File"), { files: withFiles(["a.txt"]) })
add("update/eof-not-at-end", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** End of File"), { files: withFiles(["a.txt"]) })
add("update/insert-only", envelope("*** Update File: a.txt", "@@", " one", "+inserted", " two"), { files: withFiles(["a.txt"]) })
add("update/delete-only", envelope("*** Update File: a.txt", "@@", " one", "-two", " three"), { files: withFiles(["a.txt"]) })
add("update/append-empty-old", envelope("*** Update File: a.txt", "@@", "+appended"), { files: withFiles(["a.txt"]) })
add("update/no-newline-file", envelope("*** Update File: nonl.txt", "@@", "-tail without newline", "+tail changed"), { files: withFiles(["nonl.txt"]) })
add("update/empty-file", envelope("*** Update File: empty.txt", "@@", "+first line"), { files: withFiles(["empty.txt"]) })
add("update/crlf-file", envelope("*** Update File: crlf.txt", "@@", "-beta", "+BETA"), { files: withFiles(["crlf.txt"]) })
add("update/crlf-file-exact", envelope("*** Update File: crlf.txt", "@@", "-alpha\r", "+ALPHA\r"), { files: withFiles(["crlf.txt"]) })
add("update/mixed-endings", envelope("*** Update File: mixed.txt", "@@", " l2", "-l3", "+L3"), { files: withFiles(["mixed.txt"]) })
add("update/bom-file", envelope("*** Update File: bom.txt", "@@", "-second", "+SECOND"), { files: withFiles(["bom.txt"]) })
add("update/bom-file-first-line", envelope("*** Update File: bom.txt", "@@", "-first", "+FIRST"), { files: withFiles(["bom.txt"]) })
add("update/bom-crlf", envelope("*** Update File: bomcrlf.txt", "@@", "-beta", "+BETA", "+more"), { files: withFiles(["bomcrlf.txt"]) })
add("update/unicode-lines", envelope("*** Update File: u.txt", "@@", "-\u65e5\u672c\u8a9e", "+Japanese"), { files: withFiles(["u.txt"]) })
add("update/emoji-line", envelope("*** Update File: u.txt", "@@", "-\u{1F600} emoji line", "+smile"), { files: withFiles(["u.txt"]) })
add("update/quotes-normalized", envelope("*** Update File: quotes.txt", "@@", '-say "hi" - ok', '+say "bye" - ok'), { files: withFiles(["quotes.txt"]) })
add("update/dashes-normalized", envelope("*** Update File: quotes.txt", "@@", "-next - line", "+next - LINE"), { files: withFiles(["quotes.txt"]) })
add("update/trailing-ws-file", envelope("*** Update File: ws.txt", "@@", "-  indented one", "+  indented ONE"), { files: withFiles(["ws.txt"]) })
add("update/trim-match", envelope("*** Update File: ws.txt", "@@", "-indented one", "+indented ONE"), { files: withFiles(["ws.txt"]) })
add("update/tab-trim-match", envelope("*** Update File: ws.txt", "@@", "-Tabbed", "+TABBED"), { files: withFiles(["ws.txt"]) })
add("update/nbsp-match", envelope("*** Update File: quotes.txt", "@@", "-say\u00a0\u201chi\u201d", "+hey"), { files: withFiles(["quotes.txt"]) })
add("update/latin1-refused", envelope("*** Update File: latin.txt", "@@", "-int MAX = 10;", "+int MAX = 25;"), { files: withFiles(["latin.txt"]) })
add("update/directory-target", envelope("*** Update File: dir", "@@", "-old", "+new"), { files: { dir: { dir: true } } })
add("update/missing-file", envelope("*** Update File: missing.txt", "@@", "-old", "+new"))
add("update/missing-expected", envelope("*** Update File: a.txt", "@@", "-missing", "+changed"), { files: withFiles(["a.txt"]) })
add("update/out-of-order", envelope("*** Update File: a.txt", "@@", "-three", "+THREE", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("update/first-occurrence", envelope("*** Update File: dup.txt", "@@", "-same", "+SAME"), { files: withFiles(["dup.txt"]) })
add("update/second-occurrence-by-context", envelope("*** Update File: dup.txt", "@@", "-x", "-same", "+ONE", "+SAME"), { files: withFiles(["dup.txt"]) })
add("update/identical-hunk", envelope("*** Update File: a.txt", "@@", " one", " two"), { files: withFiles(["a.txt"]) })
add("update/overlapping-chunks", envelope("*** Update File: a.txt", "@@", "-one", "-two", "+X", "@@", "-two", "+Y"), { files: withFiles(["a.txt"]) })
add("update/blank-line-in-hunk", envelope("*** Update File: blank.txt", "@@", "", "+mid", ""), { files: withFiles(["blank.txt"]) })
add("update/blank-only-missing", envelope("*** Update File: blank.txt", "@@", "-", "-", "+x"), { files: { "blank.txt": { text: "a\nb\n" } } })
add("update/blank-single-missing", envelope("*** Update File: a.txt", "@@", "-", "+x"), { files: withFiles(["a.txt"]) })
add("update/trailing-blank-old", envelope("*** Update File: a.txt", "@@", " one", "-two", "+TWO", " "), { files: withFiles(["a.txt"]) })
add("update/long-file", envelope("*** Update File: long.txt", "@@", "-row 150", "+ROW 150"), { files: withFiles(["long.txt"]) })
add("update/many-hunks", envelope("*** Update File: long.txt", ...Array.from({ length: 20 }, (_, index) => ["@@", `-row ${index * 10}`, `+ROW ${index * 10}`]).flat()), { files: withFiles(["long.txt"]) })
add("update/whitespace-only-change", envelope("*** Update File: a.txt", "@@", "-two", "+two   "), { files: withFiles(["a.txt"]) })
add("update/tab-indented-diff", envelope("*** Update File: code.ts", "@@", "   return 1", "-  return 1", "+\t\treturn 100"), { files: withFiles(["code.ts"]) })
add("update/context-only", envelope("*** Update File: a.txt", "@@", " one", " two", " three"), { files: withFiles(["a.txt"]) })
add("update/change-context-missing-eof", envelope("*** Update File: a.txt", "@@ zzz", "-three", "+THREE", "*** End of File"), { files: withFiles(["a.txt"]) })
add("update/eof-matches-last-lines", envelope("*** Update File: a.txt", "@@", " two", "-three", "+THREE", "*** End of File"), { files: withFiles(["a.txt"]) })
add("update/eof-pattern-blank-tail", envelope("*** Update File: a.txt", "@@", "-three", "+THREE", "", "*** End of File"), { files: withFiles(["a.txt"]) })
add("update/no-trailing-newline-added", envelope("*** Update File: a.txt", "@@", "-three", "+three-no-eol", "*** End of File"), { files: withFiles(["a.txt"]) })
add("update/unicode-context-change", envelope("*** Update File: u.txt", "@@ \u65e5\u672c", "-\u65e5\u672c\u8a9e", "+nihongo"), { files: withFiles(["u.txt"]) })
add("update/two-chunks-second-missing", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "", "@@", "-zzz", "+ZZZ"), { files: withFiles(["a.txt"]) })
add("update/rejects-with-first-chunk-applied", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "@@", "-four", "+FOUR"), { files: withFiles(["a.txt"]) })
add("update/bom-not-in-diff", envelope("*** Update File: bom.txt", "@@", " second", "+third"), { files: withFiles(["bom.txt"]) })
add("update/add-line-to-bomcrlf", envelope("*** Update File: bomcrlf.txt", "@@", " beta", "+gamma"), { files: withFiles(["bomcrlf.txt"]) })
add("update/one-changed-line-long", envelope("*** Update File: long.txt", "@@", "-row 199", "+row 199 changed"), { files: withFiles(["long.txt"]) })
add("update/external-approved", envelope("*** Update File: <OUT>/ext.txt", "@@", "-before", "+after"), { outside: { "ext.txt": { text: "before\n" } } })
add("update/external-denied", envelope("*** Update File: <OUT>/ext.txt", "@@", "-before", "+after"), { outside: { "ext.txt": { text: "before\n" } }, deny: "external_directory" })
add("update/edit-denied", envelope("*** Update File: a.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), deny: "edit" })
add("update/symlink-to-outside", envelope("*** Update File: link.txt", "@@", "-before", "+after"), { outside: { "ext.txt": { text: "before\n" } }, links: { "link.txt": "<OUT>/ext.txt" } })
add("update/symlink-inside", envelope("*** Update File: alias.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]), links: { "alias.txt": "<TMP>/a.txt" } })
add("update/dotdot-missing", envelope("*** Update File: sub/../rel-missing.txt", "@@", "-x", "+y"))
add("update/changed-while-asked", envelope("*** Update File: a.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/a.txt", text: "newer\n" } } })
add("update/deleted-while-asked", envelope("*** Update File: a.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "delete", path: "<TMP>/a.txt" } } })
add("update/link-swapped-while-asked", envelope("*** Update File: link.txt", "@@", "-before", "+after"), { files: { "first.txt": { text: "before\n" }, "other.txt": { text: "before\n" } }, links: { "link.txt": "<TMP>/first.txt" }, onAsk: { action: "edit", mutate: { kind: "symlink", path: "<TMP>/link.txt", target: "<TMP>/other.txt" } } })
add("update/formatted-add-bom-hunk", envelope("*** Update File: a.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]), format: "add-bom" })

// Moves.
add("move/simple", envelope("*** Update File: a.txt", "*** Move to: moved.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("move/over-existing", envelope("*** Update File: a.txt", "*** Move to: nested/moved.txt", "@@", "-one", "+ONE"), { files: { "a.txt": bases["a.txt"]!, "nested/moved.txt": { text: "existing\n" } } })
add("move/nested-destination", envelope("*** Update File: a.txt", "*** Move to: renamed/dir/name.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]) })
add("move/same-path", envelope("*** Update File: a.txt", "*** Move to: ./a.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("move/no-change-content", envelope("*** Update File: crlf.txt", "*** Move to: moved-crlf.txt", "@@", " alpha"), { files: withFiles(["crlf.txt"]) })
add("move/recase-file", envelope("*** Update File: a.txt", "*** Move to: A.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("move/recase-both-exist", envelope("*** Update File: a.txt", "*** Move to: A.txt", "@@", "-one", "+ONE"), { files: { "a.txt": bases["a.txt"]!, "A.txt": { text: "other\n" } } })
add("move/directory-case", envelope("*** Update File: Foo/a.txt", "*** Move to: foo/a.txt", "@@", "-before", "+after"), { files: { "Foo/a.txt": { text: "before\n" } } })
add("move/directory-case-both", envelope("*** Update File: Foo/a.txt", "*** Move to: foo/a.txt", "@@", "-before", "+after"), { files: { "Foo/a.txt": { text: "before\n" }, "foo/a.txt": { text: "x\n" } } })
add("move/symlink-source", envelope("*** Update File: link.txt", "*** Move to: moved-link.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]), links: { "link.txt": "<TMP>/a.txt" } })
add("move/external-destination", envelope("*** Update File: a.txt", `*** Move to: <OUT>/moved-out.txt`, "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("move/external-source", envelope("*** Update File: <OUT>/src.txt", "*** Move to: moved-in.txt", "@@", "-before", "+after"), { outside: { "src.txt": { text: "before\n" } } })
add("move/missing-parent", envelope("*** Update File: a.txt", "*** Move to: new/parent/x.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("move/destination-write-failure", envelope("*** Update File: a.txt", "*** Move to: new.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), failWrite: "new.txt" })
add("move/remove-failure", envelope("*** Update File: a.txt", "*** Move to: new.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), failRemove: "a.txt" })
add("move/chain-update-then-move", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** Move to: step.txt", "*** Update File: step.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]) })
add("move/chain-move-then-update", envelope("*** Update File: a.txt", "*** Move to: step2.txt", "@@", "-one", "+ONE", "*** Update File: step2.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]) })
add("move/then-delete-destination", envelope("*** Update File: a.txt", "*** Move to: gone.txt", "@@", "-one", "+ONE", "*** Delete File: gone.txt"), { files: withFiles(["a.txt"]) })
add("move/delete-then-move-into", envelope("*** Delete File: a.txt", "*** Update File: b.txt", "*** Move to: a.txt", "@@", "-b", "+B"), { files: { "a.txt": bases["a.txt"]!, "b.txt": { text: "b\n" } } })
add("move/external-destination-denied", envelope("*** Update File: a.txt", "*** Move to: <OUT>/denied-move.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), deny: "external_directory" })
add("move/edit-denied", envelope("*** Update File: a.txt", "*** Move to: moved-denied.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), deny: "edit" })
add("move/destination-appears-while-asked", envelope("*** Update File: a.txt", "*** Move to: appear.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/appear.txt", text: "winner\n" } } })
add("move/source-changed-while-asked", envelope("*** Update File: a.txt", "*** Move to: moved-changed.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/a.txt", text: "newer\n" } } })
add("move/empty-file", envelope("*** Update File: empty.txt", "*** Move to: empty-moved.txt", "@@", "+filled"), { files: withFiles(["empty.txt"]) })
add("move/bom-keeps", envelope("*** Update File: bom.txt", "*** Move to: bom-moved.txt", "@@", "-first", "+FIRST"), { files: withFiles(["bom.txt"]) })
add("move/external-same-folder", envelope("*** Update File: <OUT>/one.txt", "*** Move to: <OUT>/two.txt", "@@", "-one", "+ONE"), { outside: { "one.txt": { text: "one\n" } } })
add("move/destination-with-existing-dir", envelope("*** Update File: a.txt", "*** Move to: sub", "@@", "-one", "+ONE"), { files: { "a.txt": bases["a.txt"]!, sub: { dir: true } } })

// Several operations in one patch, and the order of the work.
add("multi/add-update-delete", envelope("*** Add File: created.txt", "+created", "*** Update File: a.txt", "@@", "-one", "+ONE", "*** Delete File: b.txt"), { files: { "a.txt": bases["a.txt"]!, "b.txt": { text: "b\n" } } })
add("multi/later-missing-no-writes", envelope("*** Add File: created2.txt", "+created", "*** Update File: missing.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]) })
add("multi/later-context-missing", envelope("*** Add File: created3.txt", "+c", "*** Update File: a.txt", "@@", "-nope", "+ONE"), { files: withFiles(["a.txt"]) })
add("multi/two-files-changed-while-asked", envelope("*** Update File: one.txt", "@@", "-one", "+ONE", "*** Update File: two.txt", "@@", "-two", "+TWO"), { files: { "one.txt": { text: "one\n" }, "two.txt": { text: "two\n" } }, onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/two.txt", text: "newer\n" } } })
add("multi/changed-before-second-write", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** Update File: b.txt", "@@", "-b", "+B"), { files: { "a.txt": bases["a.txt"]!, "b.txt": { text: "b\n" } }, onWrite: { when: "a.txt", mutate: { kind: "write", path: "<TMP>/b.txt", text: "external\n" } } })
add("multi/write-failure-second", envelope("*** Add File: first.txt", "+first", "*** Add File: second.txt", "+second"), { failWrite: "second.txt" })
add("multi/write-failure-first", envelope("*** Add File: first.txt", "+first", "*** Add File: second.txt", "+second"), { failWrite: "first.txt" })
add("multi/write-failure-update", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** Update File: b.txt", "@@", "-b", "+B"), { files: { "a.txt": bases["a.txt"]!, "b.txt": { text: "b\n" } }, failWrite: "b.txt" })
add("multi/remove-failure-delete", envelope("*** Delete File: first.txt", "*** Delete File: second.txt"), { files: { "first.txt": { text: "first" }, "second.txt": { text: "second" } }, failRemove: "second.txt" })
add("multi/same-file-twice", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** Update File: a.txt", "@@", "-two", "+TWO"), { files: withFiles(["a.txt"]) })
add("multi/add-then-update-same", envelope("*** Add File: fresh.txt", "+alpha", "*** Update File: fresh.txt", "@@", "-alpha", "+beta"))
add("multi/update-then-delete-then-add", envelope("*** Update File: a.txt", "@@", "-one", "+ONE", "*** Delete File: a.txt", "*** Add File: a.txt", "+again"), { files: withFiles(["a.txt"]) })
add("multi/update-move-delete", envelope("*** Update File: a.txt", "*** Move to: m.txt", "@@", "-one", "+ONE", "*** Delete File: m.txt"), { files: withFiles(["a.txt"]) })
add("multi/three-updates", envelope("*** Update File: a.txt", "@@", "-one", "+1", "*** Update File: crlf.txt", "@@", "-beta", "+2", "*** Update File: bom.txt", "@@", "-second", "+3"), { files: { "a.txt": bases["a.txt"]!, "crlf.txt": bases["crlf.txt"]!, "bom.txt": bases["bom.txt"]! } })
add("multi/external-and-local", envelope("*** Add File: local-first.txt", "+x", "*** Update File: <OUT>/ext2.txt", "@@", "-before", "+after"), { outside: { "ext2.txt": { text: "before\n" } } })
add("multi/two-external-same-parent", envelope("*** Update File: <OUT>/first.txt", "@@", "-before", "+after", "*** Update File: <OUT>/second.txt", "@@", "-before", "+after"), { outside: { "first.txt": { text: "before\n" }, "second.txt": { text: "before\n" } } })
add("multi/external-denied-after-local", envelope("*** Add File: local-b.txt", "+x", "*** Update File: <OUT>/deny.txt", "@@", "-before", "+after"), { outside: { "deny.txt": { text: "before\n" } }, deny: "external_directory" })
add("multi/one-changed-while-asked", envelope("*** Update File: one.txt", "@@", "-one", "+ONE", "*** Update File: two.txt", "@@", "-two", "+TWO"), { files: { "one.txt": { text: "one\n" }, "two.txt": { text: "two\n" } }, onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/two.txt", text: "newer\n" } } })
add("multi/delete-then-recreate-move", envelope("*** Update File: a.txt", "*** Move to: c.txt", "@@", "-one", "+ONE", "*** Add File: a.txt", "+new a"), { files: withFiles(["a.txt"]) })
add("multi/add-file-then-move-it", envelope("*** Add File: made.txt", "+made", "*** Update File: made.txt", "*** Move to: made2.txt", "@@", "-made", "+MADE"))
add("multi/many-files", envelope(...Array.from({ length: 40 }, (_, index) => [`*** Add File: many/f${index}.txt`, `+content ${index}`]).flat()))
add("multi/formatter-two-files", envelope("*** Add File: fa.txt", "+alpha", "*** Update File: a.txt", "@@", "-one", "+one!"), { files: withFiles(["a.txt"]), format: "upper" })

// Races while the question is open.
add("race/add-appears-while-asked", envelope("*** Add File: appeared.txt", "+replacement"), { onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/appeared.txt", text: "winner\n" } } })
add("race/add-overwrite-changed-while-asked", envelope("*** Add File: a.txt", "+replacement"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/a.txt", text: "changed\n" } } })
add("race/delete-changed-while-asked", envelope("*** Delete File: a.txt"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "write", path: "<TMP>/a.txt", text: "more text\n" } } })
add("race/symlink-retarget-while-asked", envelope("*** Update File: link.txt", "@@", "-before", "+after"), { files: { "first.txt": { text: "before\n" }, "other.txt": { text: "before\n" } }, links: { "link.txt": "<TMP>/first.txt" }, onAsk: { action: "edit", mutate: { kind: "symlink", path: "<TMP>/link.txt", target: "<TMP>/other.txt" } } })
add("race/update-removed-while-asked-external", envelope("*** Update File: <OUT>/gone.txt", "@@", "-before", "+after"), { outside: { "gone.txt": { text: "before\n" } }, onAsk: { action: "edit", mutate: { kind: "delete", path: "<OUT>/gone.txt" } } })
add("race/move-source-link-while-asked", envelope("*** Update File: a.txt", "*** Move to: race-moved.txt", "@@", "-one", "+ONE"), { files: withFiles(["a.txt"]), onAsk: { action: "edit", mutate: { kind: "delete", path: "<TMP>/a.txt" } } })

// Formatters.
const formatPairs: Array<[string, string, string]> = [
  ["a.txt", "two", "TWO"],
  ["crlf.txt", "beta", "BETA"],
  ["bom.txt", "second", "SECOND"],
  ["bomcrlf.txt", "beta", "BETA"],
  ["mixed.txt", "l3", "L3"],
]
for (const [base, oldLine, newLine] of formatPairs) {
  for (const format of ["upper", "strip-bom", "add-bom", "trim-trailing"] as const) {
    add(`format/update/${base}/${format}`, envelope(`*** Update File: ${base}`, "@@", `-${oldLine}`, `+${newLine}`), { files: withFiles([base]), format })
  }
}
for (const format of ["upper", "strip-bom", "add-bom", "trim-trailing"] as const) {
  add(`format/add/${format}`, envelope("*** Add File: fmt-add.txt", "+  spaced  ", "+bom \uFEFFx"), { format })
  add(`format/move/${format}`, envelope("*** Update File: a.txt", "*** Move to: fmt-moved.txt", "@@", "-one", "+ONE  "), { files: withFiles(["a.txt"]), format })
}

// The diff shown in the question: the file names, indentation and line endings.
add("diff/long-changes", envelope("*** Update File: long.txt", "@@", "-row 30", "+row thirty", "@@", "-row 31", "+row thirty-one"), { files: withFiles(["long.txt"]) })
add("diff/no-newline-update", envelope("*** Update File: nonl.txt", "@@", "-tail without newline", "+tail"), { files: withFiles(["nonl.txt"]) })
add("diff/delete-no-newline", envelope("*** Delete File: nonl.txt"), { files: withFiles(["nonl.txt"]) })
add("diff/delete-long", envelope("*** Delete File: long.txt"), { files: withFiles(["long.txt"]) })
add("diff/add-indented-block", envelope("*** Add File: block.ts", "+    if (x) {", "+        run();", "+    }"))
add("diff/update-indented-block", envelope("*** Update File: code.ts", "@@ function run() {", "-  return 1", "+    return 1", "+    // note"), { files: withFiles(["code.ts"]) })
add("diff/crlf-to-lf-add", envelope("*** Add File: lf-only.txt", "+x", "+y"))

const definitions = { patch: await describePatch() }

const results: unknown[] = []
for (const item of cases) results.push(await runCase(item))

fs.writeFileSync(path.join(here, "patch-cases.json"), JSON.stringify({ definitions, cases: results }, null, 1) + "\n")
console.log(JSON.stringify({ patchCases: results.length }))
