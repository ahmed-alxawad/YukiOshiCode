/**
 * Golden cases for the read tool. Every expected value is produced by running the real TypeScript read tool
 * (packages/core) on temporary folders; nothing here is typed in by hand. The data is made up. Temporary folders
 * appear in the output only as the placeholders <TMP> and <OUT>, and the cases describe their files with small
 * recipes (text, hex, repeated text, numbered lines) so the stored JSON stays small.
 *
 * Run from the root of the TypeScript worktree, which holds node_modules, with TMPDIR set to a temporary folder:
 *   export TMPDIR=<temp folder>
 *   bun crates/tools/tests/golden/read/make.ts
 * The preload imported first moves HOME, the XDG folders and the database into temporary folders, so the run never
 * reads or writes the real data of the computer.
 */
// The preload moves HOME, XDG and the database into a temporary folder. It must load before anything else.
import "../../../../../packages/core/test/preload.ts"
import fs from "node:fs"
import path from "node:path"
import { execFileSync } from "node:child_process"
import { Effect, Layer } from "../../../../../packages/core/node_modules/effect/dist/index.js"
import { AppNodeBuilder } from "../../../../../packages/core/src/effect/app-node-builder.ts"
import { LayerNode } from "../../../../../packages/util/src/effect/layer-node.ts"
import { makeLocationNode } from "../../../../../packages/util/src/effect/app-node.ts"
import { Environment } from "../../../../../packages/core/src/environment/index.ts"
import { Config } from "../../../../../packages/core/src/config.ts"
import { FileAccess } from "../../../../../packages/core/src/file-access.ts"
import { Flag } from "../../../../../packages/core/src/flag.ts"
import { FSUtil } from "../../../../../packages/util/src/fs-util.ts"
import { Image } from "../../../../../packages/core/src/image.ts"
import { InstructionDiscovery } from "../../../../../packages/core/src/instruction-discovery.ts"
import { LSP } from "../../../../../packages/core/src/lsp.ts"
import { Location } from "../../../../../packages/core/src/location.ts"
import { Permission } from "../../../../../packages/core/src/permission.ts"
import { AbsolutePath } from "../../../../../packages/core/src/schema.ts"
import { Session } from "../../../../../packages/core/src/session.ts"
import { SessionInstructions } from "../../../../../packages/core/src/session/instructions.ts"
import { Skill } from "../../../../../packages/core/src/skill.ts"
import { Tool } from "../../../../../packages/core/src/tool.ts"
import { ReadTool } from "../../../../../packages/core/src/tool/plugin/read.ts"
import { toolDefinitions, executeTool, registerToolPlugin, toolIdentity, lspStandIn } from "../../../../../packages/core/test/lib/tool"
import { permissionLayer } from "../../../../../packages/core/test/lib/permission"
import { location } from "../../../../../packages/core/test/fixture/location"
import { tmpdir } from "../../../../../packages/core/test/fixture/tmpdir"

const here = path.dirname(new URL(import.meta.url).pathname)
const sessionID = Session.ID.make("ses_golden_read")

/** How to build a file's bytes. Numbered lines are `String(i)` padded with `fill` to `width`, joined by `sep`. */
type Bytes =
  | { text: string }
  | { hex: string }
  | { repeat: string; count: number }
  | { numbered: { count: number; width: number; fill: string; sep: string; tail?: boolean } }

type Item =
  | ({ path: string; patch?: Array<{ at: number; hex: string }>; pad?: number } & Bytes)
  | { path: string; dir: true }
  | { path: string; fifo: true }
  | { path: string; link: string }

type Params = { offset?: number; limit?: number }

interface Case {
  name: string
  input: Params & { path: string }
  files?: Item[]
  outside?: Item[]
  /** The folder the tool's location is, relative to the temporary folder. */
  cwd?: string
  deny?: string
}

const build = (spec: Bytes): Buffer => {
  if ("text" in spec) return Buffer.from(spec.text, "utf8")
  if ("hex" in spec) return Buffer.from(spec.hex, "hex")
  if ("repeat" in spec) return Buffer.from(spec.repeat.repeat(spec.count), "utf8")
  const { count, width, fill, sep, tail } = spec.numbered
  const lines = Array.from({ length: count }, (_, index) => String(index + 1).padEnd(width, fill))
  return Buffer.from(lines.join(sep) + (tail ? sep : ""), "utf8")
}

/** Replaces the placeholders with the real temporary folders. */
const expand = (value: string, tmp: string, out: string) => value.replaceAll("<TMP>", tmp).replaceAll("<OUT>", out)

/** Replaces the real temporary folders with the placeholders. */
const collapse = (value: string, tmp: string, out: string) => value.replaceAll(tmp, "<TMP>").replaceAll(out, "<OUT>")

const writeItems = (root: string, items: Item[] | undefined, tmp: string, out: string) => {
  for (const item of items ?? []) {
    const target = path.join(root, item.path)
    fs.mkdirSync(path.dirname(target), { recursive: true })
    if ("dir" in item) fs.mkdirSync(target, { recursive: true })
    else if ("fifo" in item) execFileSync("mkfifo", [target])
    else if ("link" in item) fs.symlinkSync(expand(item.link, tmp, out), target)
    else {
      const bytes = build(item as Bytes)
      const padded = "pad" in item && item.pad !== undefined && bytes.length < item.pad ? Buffer.concat([bytes, Buffer.alloc(item.pad - bytes.length)]) : bytes
      for (const patch of "patch" in item ? (item.patch ?? []) : []) padded.set(Buffer.from(patch.hex, "hex"), patch.at)
      fs.writeFileSync(target, padded)
    }
  }
}

const fixtureNodes = [
  Tool.node,
  FileAccess.node,
  Image.node,
  Permission.node,
  SessionInstructions.node,
  InstructionDiscovery.node,
  Skill.node,
  FSUtil.node,
  Environment.node,
  Location.node,
  Config.node,
  Flag.node,
  LSP.node,
]

const readNode = makeLocationNode({
  name: "golden/read-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(ReadTool.Plugin)),
  deps: fixtureNodes,
})

/** Runs one read call on the real tool and returns what the model and the user see. */
const runCase = async (item: Case) => {
  const tmp = await tmpdir("yukioshi-golden-")
  const out = await tmpdir("yukioshi-golden-out-")
  try {
    writeItems(tmp.path, item.files, tmp.path, out.path)
    writeItems(out.path, item.outside, tmp.path, out.path)
    const cwd = path.join(tmp.path, item.cwd ?? ".")
    const asks: Array<{ action: string; resources: string[] }> = []
    const permission = permissionLayer({
      allows: (input) => Effect.succeed(input.resources.every((resource) => resource !== item.deny)),
      assert: (input) =>
        Effect.sync(() => {
          asks.push({ action: input.action, resources: [...input.resources] })
        }).pipe(
          Effect.andThen(
            item.deny !== undefined && input.resources.includes(item.deny)
              ? Effect.fail(new Permission.BlockedError({ rules: [], permission: input.action, resources: input.resources }))
              : Effect.void,
          ),
        ),
    })
    const activeLocation = Layer.succeed(
      Location.Service,
      Location.Service.of(location({ directory: AbsolutePath.make(cwd) })),
    )
    const input = JSON.parse(expand(JSON.stringify(item.input), tmp.path, out.path))
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      return yield* executeTool(registry, {
        sessionID,
        ...toolIdentity,
        call: { type: "tool-call" as const, id: "call-golden-read", name: "read", input },
      })
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, readNode]), [
          Location.node.replace(activeLocation),
          LSP.node.replace(lspStandIn),
          Permission.node.replace(permission),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    )
    const result = await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
    const result_ = {
      status: result.status,
      content: result.status === "completed" ? (result.content ?? null) : null,
      metadata: result.status === "completed" ? (result.metadata ?? null) : null,
      error: result.status === "error" ? { type: result.error.type, message: result.error.message } : null,
      asks,
    }
    const text = collapse(JSON.stringify(result_), tmp.path, out.path)
    return { name: item.name, input: item.input, cwd: item.cwd ?? null, files: item.files ?? [], outside: item.outside ?? [], deny: item.deny ?? null, ...JSON.parse(text) }
  } finally {
    await tmp[Symbol.asyncDispose]()
    await out[Symbol.asyncDispose]()
  }
}

// The text of the file: 2000 lines, 50 KB, and the line-number shapes the tool shows.
const numbered = (count: number, width = 20, sep = "\n", tail = false) => ({ numbered: { count, width, fill: "x", sep, tail } })
const SMALL = [
  { name: "hello", spec: { text: "hello" } },
  { name: "hello-nl", spec: { text: "hello\n" } },
  { name: "three", spec: { text: "a\nb\nc\n" } },
  { name: "blank-middle", spec: { text: "alpha\n\nomega\n" } },
  { name: "newline-only", spec: { text: "\n" } },
  { name: "empty", spec: { text: "" } },
  { name: "crlf", spec: { text: "one\r\ntwo\r\nthree\r\n" } },
  { name: "crlf-mixed", spec: { text: "one\r\ntwo\nthree" } },
  { name: "bom-start", spec: { hex: "efbbbf" + Buffer.from("bom line\nsecond\n").toString("hex") } },
  { name: "bom-middle", spec: { text: "mid\uFEFF bom\n" } },
  { name: "gif-prefix-text", spec: { text: "GIF8 is text" } },
  { name: "accents", spec: { text: "caf\u00e9\nna\u00efve\n\u4f60\u597d\n" } },
  { name: "invalid-utf8", spec: { hex: "686980" } },
  { name: "nul-middle", spec: { text: "one\n\u0000\ntwo\n" } },
  { name: "tabs-spaces", spec: { text: "\tindented\n    four\n" } },
]
const PARAMS: Params[] = [{}, { offset: 1 }, { offset: 2, limit: 1 }, { limit: 1 }, { limit: 2 }, { offset: 0 }, { offset: -1 }, { offset: -2, limit: 1 }, { offset: 99 }, { offset: 3, limit: 5 }, { limit: 3 }]

const cases: Case[] = []

for (const small of SMALL)
  for (const params of PARAMS) {
    const suffix = Object.entries(params).map(([key, value]) => `${key}=${value}`).join(",") || "whole"
    cases.push({
      name: `text ${small.name} ${suffix}`,
      input: { path: "lines.txt", ...params },
      files: [{ path: "lines.txt", ...small.spec }],
    })
  }

const LARGE: Array<{ name: string; spec: Bytes; params: Params; patch?: Array<{ at: number; hex: string }> }> = [
  { name: "numbered 2000 lines", spec: numbered(2000, 20, "\n", true), params: {} },
  { name: "numbered 2001 lines", spec: numbered(2001, 20, "\n", true), params: {} },
  { name: "numbered 2001 lines limit", spec: numbered(2001, 20, "\n", true), params: { offset: 2000, limit: 5 } },
  { name: "numbered 3000 lines 100 wide", spec: numbered(3000, 100, "\n", true), params: {} },
  { name: "numbered 3000 lines past end", spec: numbered(3000, 100, "\n", true), params: { offset: 3001 } },
  { name: "numbered 3000 lines tail", spec: numbered(3000, 100, "\n", true), params: { offset: -3 } },
  { name: "numbered 3000 lines tail 50", spec: numbered(3000, 100, "\n", true), params: { offset: -50 } },
  { name: "numbered 3000 lines tail 5000", spec: numbered(3000, 100, "\n", true), params: { offset: -5000 } },
  { name: "numbered 3000 lines crlf tail", spec: numbered(3000, 100, "\r\n", false), params: { offset: -3 } },
  { name: "numbered 3000 lines crlf past end", spec: numbered(3000, 100, "\r\n", false), params: { offset: 3001, limit: 5 } },
  { name: "numbered 3000 lines mid", spec: numbered(3000, 100, "\n", true), params: { offset: 2950, limit: 10 } },
  { name: "numbered 4000 lines unterminated", spec: numbered(4000, 40, "\n", false), params: { offset: 3900 } },
  { name: "numbered 60000 lines", spec: numbered(60000, 50, "\n", true), params: { offset: -5 } },
  { name: "numbered 60000 lines past", spec: numbered(60000, 50, "\n", true), params: { offset: 70000, limit: 3 } },
  { name: "numbered 60000 lines deep", spec: numbered(60000, 50, "\n", true), params: { offset: 45000, limit: 2 } },
  { name: "numbered 60000 lines far", spec: numbered(60000, 50, "\n", true), params: { offset: -10000, limit: 3 } },
  { name: "wide lines 3000 bytes", spec: { numbered: { count: 200, width: 3000, fill: "w", sep: "\n", tail: true } }, params: { offset: -100 } },
  { name: "wide lines past end", spec: { numbered: { count: 200, width: 3000, fill: "w", sep: "\n", tail: true } }, params: { offset: 201 } },
  { name: "long line 2000 chars", spec: { repeat: "a", count: 1999 }, params: { limit: 1 } },
  { name: "long line 60 KB second", spec: { text: "one\n" + "z".repeat(60 * 1024) + "\nthree\n" }, params: { offset: 2 } },
  { name: "long line 300 KB last", spec: { text: build(numbered(10)).toString() + "\n" + "z".repeat(300 * 1024) }, params: { offset: 12 } },
  { name: "long line 300 KB tail", spec: { text: build(numbered(10)).toString() + "\n" + "z".repeat(300 * 1024) }, params: { offset: -20 } },
  { name: "long line 300 KB tail small", spec: { text: build(numbered(10)).toString() + "\n" + "z".repeat(300 * 1024) }, params: { offset: -5 } },
  { name: "one page after 256 KB", spec: { text: "a".repeat(300 * 1024) + "\nsecond\n" }, params: { offset: 2, limit: 1 } },
  { name: "newline at chunk boundary", spec: { text: "a".repeat(256 * 1024 - 1) + "\nsecond\n" }, params: { offset: 2, limit: 1 } },
  { name: "nul after page", spec: { text: "x".repeat(256 * 1024) + "\nselected\n\u0000\ntail" }, params: { offset: 2, limit: 1 } },
  { name: "nul after page negative", spec: { text: "x".repeat(256 * 1024) + "\nselected\n\u0000\ntail" }, params: { offset: -3 } },
  { name: "nul after page past end", spec: { text: "x".repeat(256 * 1024) + "\nselected\n\u0000\ntail" }, params: { offset: 5, limit: 1 } },
  { name: "split bom past end", spec: { text: "x".repeat(256 * 1024 - 2) + "\n\uFEFFselected" }, params: { offset: 3, limit: 1 } },
  { name: "split bom negative", spec: { text: "x".repeat(256 * 1024 - 2) + "\n\uFEFFselected" }, params: { offset: -1, limit: 1 } },
  { name: "nul in skipped line", spec: { hex: Buffer.from("one").toString("hex") + "0a" + "00" + "0a" + Buffer.from("two\n").toString("hex") }, params: { offset: 2, limit: 1 } },
  { name: "nul early in tail", spec: { numbered: { count: 60000, width: 50, fill: "x", sep: "\n", tail: true } }, params: { offset: -5 }, patch: [{ at: 10, hex: "00" }] },
  { name: "nul early past end", spec: { numbered: { count: 60000, width: 50, fill: "x", sep: "\n", tail: true } }, params: { offset: 70000 }, patch: [{ at: 10, hex: "00" }] },
  { name: "byte limit 1 MB", spec: { repeat: "é".repeat(799) + "x\n", count: 32 }, params: {} },
  { name: "invalid bytes budget", spec: { repeat: "\u00ff".repeat(0) + "xx".repeat(0) + "\u0080".repeat(1000) + "\n", count: 25 }, params: {} },
]
for (const large of LARGE) cases.push({ name: large.name, input: { path: "big.txt", ...large.params }, files: [{ path: "big.txt", ...large.spec, patch: large.patch }] })

// Directories: ordering uses localeCompare, directories first, symbolic links listed as entries.
const dirFiles: Item[] = [
  { path: "folder/a.txt", text: "x" },
  { path: "folder/Zeta.md", text: "x" },
  { path: "folder/beta.md", text: "x" },
  { path: "folder/Alpha.md", text: "x" },
  { path: "folder/10.txt", text: "x" },
  { path: "folder/2.txt", text: "x" },
  { path: "folder/_private.ts", text: "x" },
  { path: "folder/-dash.ts", text: "x" },
  { path: "folder/caf\u00e9.txt", text: "x" },
  { path: "folder/cafe.txt", text: "x" },
  { path: "folder/Cafe2.txt", text: "x" },
  { path: "folder/a b.txt", text: "x" },
  { path: "folder/sub/one.txt", text: "x" },
  { path: "folder/Sub2/one.txt", text: "x" },
  { path: "folder/zz/one.txt", text: "x" },
  { path: "folder/a.b.c", text: "x" },
  { path: "folder/a(1).txt", text: "x" },
  { path: "folder/\u00c5ngstr\u00f6m.md", text: "x" },
  { path: "folder/ångström2.md", text: "x" },
]
const ITEMS_WITH_LINKS: Item[] = [{ path: "folder/broken", link: "<TMP>/missing.txt" }, { path: "folder/escape", link: "<OUT>/target.txt" }]
for (const params of [{}, { offset: 2, limit: 1 }, { offset: 0, limit: 4 }, { offset: 5 }, { offset: 40 }, { limit: 3 }, { offset: -1 }]) {
  cases.push({
    name: `dir ${JSON.stringify(params)}`,
    input: { path: "folder", ...(params as Params) },
    files: dirFiles,
  })
  cases.push({
    name: `dir links ${JSON.stringify(params)}`,
    input: { path: "folder", ...(params as Params) },
    files: [...dirFiles, ...ITEMS_WITH_LINKS],
    outside: [{ path: "target.txt", text: "x" }],
  })
}
// Names that differ in case, digits, punctuation, spaces, accents and combining marks, sorted as localeCompare sorts them.
const COLLATE = ["-a", "_b", "a", "A", "a-b", "a_b", "a b", "a.b", "a'b", "a(b", "a1", "a10", "a9", "A1", "\u00e4", "az", "Az", "aZ", "\u00e9", "e\u0301t", "e", "E", "f", "1", "10", "9", "#x", "~t", "@at", "+plus", "zz", "Zz", "\u00df", "ss", "\ufb01", "fi", "x.tar.gz", "x.TAR", "x"]
cases.push({ name: "dir collation", input: { path: "collate" }, files: COLLATE.map((name) => ({ path: `collate/${name}`, text: "x" })) })
cases.push({ name: "dir collation dirs", input: { path: "collate" }, files: [...COLLATE.slice(0, 12).map((name) => ({ path: `collate/${name}`, text: "x" })), ...COLLATE.slice(12, 20).map((name) => ({ path: `collate/${name}/x`, text: "x" }))] })
cases.push({ name: "dir empty", input: { path: "empty" }, files: [{ path: "empty", dir: true }] })
cases.push({ name: "dir empty offset", input: { path: "empty", offset: 4 }, files: [{ path: "empty", dir: true }] })
cases.push({ name: "dir symlink", input: { path: "link" }, files: [{ path: "target/file.txt", text: "hello" }, { path: "link", link: "<TMP>/target" }] })
cases.push({ name: "dir symlink to file read", input: { path: "alias.txt" }, files: [{ path: "real.txt", text: "hi\n" }, { path: "alias.txt", link: "<TMP>/real.txt" }] })
cases.push({ name: "dir root", input: { path: "." }, files: [{ path: "a.txt", text: "x" }, { path: "b/c.txt", text: "x" }] })
cases.push({ name: "dir negative offset", input: { path: "folder", offset: -1 }, files: [{ path: "folder/a.txt", text: "x" }] })
cases.push({ name: "dir negative offset missing", input: { path: "src", offset: -1 }, files: [{ path: "a.txt", text: "a\n" }] })
cases.push({ name: "dir 2500 entries", input: { path: "many" }, files: Array.from({ length: 2500 }, (_, i) => ({ path: `many/f${String(i).padStart(4, "0")}.txt`, text: "x" })) })
cases.push({ name: "dir 2500 entries offset", input: { path: "many", offset: 2400 }, files: Array.from({ length: 2500 }, (_, i) => ({ path: `many/f${String(i).padStart(4, "0")}.txt`, text: "x" })) })

// Media: sniffed by content, not by name; PDF and images are sent as data URIs.
const PNG = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082"
const JPEG = "ffd8ffe000104a46494600010100000100010000ffdb00430006040506050406060506070706080a100a0a09090a140e0f0c1017141818171416161a1d251f1a1b231c1616202c20232627292a29191f2d302d283025282928ffdb0043010707070a080a130a0a13281a161a2828282828282828282828282828282828282828282828282828282828282828282828282828282828282828282828282828ffc00011080004000403012200021101031101ffc4001f0000010501010101010100000000000000000102030405060708090a0bffc400b5100002010303020403050504040000017d01020300041105122131410613516107227114328191a1082342b1c11552d1f02433627282090a161718191a25262728292a3435363738393a434445464748494a535455565758595a636465666768696a737475767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9faffc4001f0100030101010101010101010000000000000102030405060708090a0bffc400b51100020102040403040705040400010277000102031104052131061241510761711322328108144291a1b1c109233352f0156272d10a162434e125f11718191a262728292a35363738393a434445464748494a535455565758595a636465666768696a737475767778797a82838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9cad2d3d4d5d6d7d8d9dae2e3e4e5e6e7e8e9eaf2f3f4f5f6f7f8f9faffda000c03010002110311003f00e128a28af3cfd7cfffd9"
const GIF = "474946383961" + "01000100800000000000ffffff2c00000000010001000002024401003b"
const WEBP = "524946461e000000574542505650384c110000002f03c0000007508f2297a7ff8188e87f0000"
cases.push({ name: "media png", input: { path: "pic.png" }, files: [{ path: "pic.png", hex: PNG }] })
cases.push({ name: "media png renamed txt", input: { path: "pic.txt" }, files: [{ path: "pic.txt", hex: PNG }] })
cases.push({ name: "media jpeg", input: { path: "photo" }, files: [{ path: "photo", hex: JPEG }] })
cases.push({ name: "media gif87", input: { path: "anim" }, files: [{ path: "anim", hex: "474946383761" + GIF.slice(12) }] })
cases.push({ name: "media gif89 txt", input: { path: "pixel.txt" }, files: [{ path: "pixel.txt", hex: GIF }] })
cases.push({ name: "media webp", input: { path: "a.webp" }, files: [{ path: "a.webp", hex: WEBP }] })
cases.push({ name: "media pdf", input: { path: "document.pdf" }, files: [{ path: "document.pdf", text: "%PDF-1.7\ncontent" }] })
cases.push({ name: "media pdf paged", input: { path: "document.pdf", offset: 2, limit: 1 }, files: [{ path: "document.pdf", text: "%PDF-1.7\ncontent" }] })
cases.push({ name: "media pdf named docx", input: { path: "notes.docx" }, files: [{ path: "notes.docx", text: "%PDF-1.4\nbody" }] })
cases.push({ name: "media text with png name", input: { path: "text.png" }, files: [{ path: "text.png", text: "plain text\n" }] })
cases.push({ name: "media pdf later marker", input: { path: "late.pdf" }, files: [{ path: "late.pdf", hex: Buffer.from("junk\n").toString("hex") + Buffer.from("%PDF-1.5").toString("hex") + "0a25e2e3cfd3" + "00" + "0a" }] })
cases.push({ name: "media too large", input: { path: "huge.png" }, files: [{ path: "huge.png", hex: PNG, pad: 20 * 1024 * 1024 + 1 }] })
cases.push({ name: "media text not sniffed", input: { path: "readme.md" }, files: [{ path: "readme.md", text: "# title\n" }] })
cases.push({ name: "binary archive", input: { path: "archive.dat", offset: 2, limit: 1 }, files: [{ path: "archive.dat", text: "one\narchive\u0000\n" }] })
cases.push({ name: "binary whole", input: { path: "archive.dat" }, files: [{ path: "archive.dat", hex: "00010203" }] })
cases.push({ name: "binary early paged", input: { path: "early.bin", offset: 2, limit: 1 }, files: [{ path: "early.bin", hex: "6f6e650a0074776f0a" }] })

// Missing paths and recovery.
cases.push({ name: "missing plain", input: { path: "__missing_read_target__.txt" }, files: [{ path: "x.txt", text: "x" }] })
cases.push({
  name: "missing suggestions",
  input: { path: "__missing_read_target__.txt" },
  files: ["__missing_read_target__.txt.bak", "copy___missing_read_target__.txt", "old___missing_read_target__.txt", "other___missing_read_target__.txt", "unrelated.txt"].map((name) => ({ path: name, text: "x" })),
})
cases.push({
  name: "missing ranked",
  input: { path: "config.ts" },
  files: ["acnfig.ts", "cconfig.ts", "config.json", "Config.ts"].map((name) => ({ path: name, text: "x" })),
})
cases.push({
  name: "missing ranked after removal",
  input: { path: "config.ts" },
  files: ["acnfig.ts", "cconfig.ts", "config.json"].map((name) => ({ path: name, text: "x" })),
})
cases.push({ name: "missing folder", input: { path: "__missing_read_folder__/src/file.ts" }, files: [{ path: "__missing_read_folder__-old/x.txt", text: "x" }] })
cases.push({ name: "missing typo folder", input: { path: "libs/x.ts" }, files: [{ path: "lib/x.ts", text: "x" }] })
cases.push({ name: "missing close name in folder", input: { path: "typo/conifg.ts" }, files: [{ path: "typo/config.ts", text: "x" }, { path: "typo/db.ts", text: "x" }] })
cases.push({ name: "missing ext swap", input: { path: "ext/config.yml" }, files: [{ path: "ext/config.yaml", text: "x" }] })
cases.push({ name: "missing unrelated", input: { path: "short/ui.ts" }, files: [{ path: "short/db.ts", text: "x" }, { path: "short/io.ts", text: "x" }, { path: "short/api.ts", text: "x" }, { path: "short/build.ts", text: "x" }] })
cases.push({ name: "missing case-insensitive", input: { path: "case/readme.md" }, files: [{ path: "case/README.md", text: "x" }] })
cases.push({ name: "missing in workspace only", input: { path: "__only_in_workspace__/file.ts" }, files: [{ path: "__only_in_workspace__/file.tsx", text: "x" }] })
cases.push({ name: "missing parent file", input: { path: "a.txt/inside.txt" }, files: [{ path: "a.txt", text: "x" }] })
cases.push({ name: "nbsp recovered", input: { path: "Screenshot 2026-08-27 3.15 PM.png" }, files: [{ path: "Screenshot 2026-08-27 3.15\u202fPM.png", text: "hello" }] })
cases.push({ name: "nbsp recovered text", input: { path: "report final.txt" }, files: [{ path: "report\u00a0final.txt", text: "hello" }, { path: "other.txt", text: "x" }] })
cases.push({ name: "ambiguous recovery", input: { path: "report final.txt" }, files: [{ path: "report\u00a0final.txt", text: "a" }, { path: "report\u202ffinal.txt", text: "b" }] })
cases.push({ name: "recovery directory", input: { path: "report final" }, files: [{ path: "report\u00a0final/x.txt", text: "a" }] })
cases.push({ name: "recovery denied", input: { path: "report final.txt" }, files: [{ path: "report\u202ffinal.txt", text: "hello" }], deny: "report\u202ffinal.txt" })
cases.push({ name: "recovery external", input: { path: "<OUT>/report final.txt" }, outside: [{ path: "report\u202ffinal.txt", text: "hello" }] })
cases.push({ name: "parent-root path", input: { path: "<TMP>/src/a.ts" }, cwd: "repo", files: [{ path: "repo/src/a.ts", text: "x" }] })
cases.push({ name: "parent-root path two", input: { path: "<TMP>/src/a.ts" }, cwd: "repo", files: [{ path: "repo/src/a.ts", text: "x" }, { path: "src/a.tsx", text: "x" }] })
cases.push({ name: "missing folder absolute", input: { path: "<TMP>/__missing__/x.ts" }, files: [{ path: "__missing__-old/y.ts", text: "x" }] })

// Permission and paths outside the location.
cases.push({ name: "denied read", input: { path: "README.md" }, files: [{ path: "README.md", text: "hello" }], deny: "README.md" })
cases.push({ name: "denied listing", input: { path: "src" }, files: [{ path: "src/a.ts", text: "x" }], deny: "src" })
cases.push({ name: "external read", input: { path: "<OUT>/notes.txt" }, outside: [{ path: "notes.txt", text: "hello" }] })
cases.push({ name: "external listing", input: { path: "<OUT>" }, outside: [{ path: "a.txt", text: "x" }, { path: "sub/b.txt", text: "y" }] })
cases.push({ name: "external missing", input: { path: "<OUT>/nope.txt" }, outside: [{ path: "a.txt", text: "x" }] })
cases.push({ name: "fifo is not a file", input: { path: "pipe" }, files: [{ path: "pipe", fifo: true }] })
cases.push({ name: "fifo paged", input: { path: "pipe", offset: 1 }, files: [{ path: "pipe", fifo: true }] })
cases.push({ name: "fifo in listing", input: { path: "dir" }, files: [{ path: "dir/a.txt", text: "x" }, { path: "dir/pipe", fifo: true }] })
cases.push({ name: "empty path directory", input: { path: "." }, files: [] })
cases.push({ name: "dot file", input: { path: ".env.sample" }, files: [{ path: ".env.sample", text: "KEY=value\n" }] })
cases.push({ name: "missing read limit one", input: { path: "missing.txt", limit: 1 }, files: [] })

const generate = async () => {
  const results = []
  for (const item of cases) results.push(await runCase(item))
  return results
}

const schema = async () => {
  const tmp = await tmpdir("yukioshi-golden-")
  try {
    const activeLocation = Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })))
    const program = Effect.gen(function* () {
      const registry = yield* Tool.Service
      const definitions = yield* toolDefinitions(registry)
      return definitions.find((definition) => definition.name === "read")
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(LayerNode.group([Tool.node, readNode]), [
          Location.node.replace(activeLocation),
          LSP.node.replace(lspStandIn),
          Permission.node.replace(permissionLayer()),
          Config.node.replace(Config.testLayer()),
        ]),
      ),
    )
    const definition = await Effect.runPromise(program.pipe(Effect.scoped, Effect.provide(Layer.succeed(Flag.Overrides, undefined))))
    return { description: definition?.description ?? null, parameters: definition?.inputSchema ?? null }
  } finally {
    await tmp[Symbol.asyncDispose]()
  }
}

const main = async () => {
  const results = await generate()
  const definition = await schema()
  const outputFile = path.join(here, "read-cases.json")
  fs.writeFileSync(outputFile, JSON.stringify({ definition, cases: results }, null, 2) + "\n")
  console.log(`wrote ${results.length} cases to ${outputFile}`)
}

void main()
