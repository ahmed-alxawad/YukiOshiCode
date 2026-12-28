import { LSP } from "@yukioshi/core/lsp"
import { describe, expect, test } from "bun:test"
import fs from "fs/promises"
import os from "os"
import path from "path"
import { DateTime, Effect, Layer } from "effect"
import { Agent } from "@yukioshi/core/agent"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Config } from "@yukioshi/core/config"
import { Flag } from "@yukioshi/core/flag"
import { Database } from "@yukioshi/core/database/database"
import { Bus } from "@yukioshi/core/bus"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { Image } from "@yukioshi/core/image"
import { Location } from "@yukioshi/core/location"
import { FileAccess } from "@yukioshi/core/file-access"
import { InstructionDiscovery } from "@yukioshi/core/instruction-discovery"
import { Environment } from "@yukioshi/core/environment/index"
import { Machines } from "@yukioshi/core/machine/machines"
import { Model } from "@yukioshi/core/model"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Workspace } from "@yukioshi/core/workspace"
import { Permission } from "@yukioshi/core/permission"
import { Project } from "@yukioshi/core/project"
import { Provider } from "@yukioshi/core/provider"
import { ReadTool } from "@yukioshi/core/tool/plugin/read"
import { ReadToolFileSystem } from "@yukioshi/core/tool/read-filesystem"
import { SessionEvent } from "@yukioshi/core/session/event"
import { SessionExecution } from "@yukioshi/core/session/execution"
import { SessionHistory } from "@yukioshi/core/session/history"
import { SessionInstructions } from "@yukioshi/core/session/instructions"
import { SessionMessage } from "@yukioshi/core/session/message"
import { SessionProjector } from "@yukioshi/core/session/projector"
import { SessionStore } from "@yukioshi/core/session/store"
import { Session } from "@yukioshi/core/session"
import { Skill } from "@yukioshi/core/skill"
import { toLLMMessages } from "@yukioshi/core/session/runner/to-llm-message"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { Tool } from "@yukioshi/core/tool"
import { location, tempLocationLayer } from "./fixture/location"
import { makeWorker } from "./fixture/machine-worker"
import { withTempDir } from "./fixture/tmpdir"
import { trustFolder, trustLocation } from "./lib/project-trust"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { testEffect } from "./lib/effect"
import { permissionLayer } from "./lib/permission"
import { globalProjectNode } from "./lib/project"
import { executeTool, lspStandIn, registerToolPlugin } from "./lib/tool"

const readToolNode = makeLocationNode({
  name: "test/read-tool-plugin",
  layer: Layer.effectDiscard(registerToolPlugin(ReadTool.Plugin)),
  deps: [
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
    LSP.node,
    Config.node,
    Flag.node,
  ],
})

const permission = permissionLayer({ assert: () => Effect.void })
const config = Config.testLayer()
const imageLayer = AppNodeBuilder.build(Image.node, [Config.node.replace(config)])

const testLayer = AppNodeBuilder.build(
  LayerNode.group([
    Database.node,
    Bus.node,
    SessionProjector.node,
    SessionStore.node,
    Session.node,
    Location.node,
    FSUtil.node,
    FileAccess.node,
    readToolNode,
    Tool.node,
    PluginHooks.node,
    SessionInstructions.node,
    Machines.node,
    Skill.node,
    Global.node,
    Image.node,
  ]),
  [
    Project.node.replace(globalProjectNode),
    SessionExecution.node.replace(SessionExecution.noopLayer),
    Location.node.replace(tempLocationLayer),
    Permission.node.replace(permission),
    Config.node.replace(config),
    LSP.node.replace(lspStandIn),
    Image.node.replace(imageLayer),
    Flag.node.replace(Flag.testLayer([], { overrides: "machines" })),
  ],
)

const it = testEffect(testLayer)
const bytes = (value: string) => new TextEncoder().encode(value)

const identity = {
  agent: Agent.ID.make("build"),
  messageID: SessionMessage.ID.make("msg_nearby"),
}
const readCall = (
  sessionID: Session.ID,
  id: string,
  readPath: string,
  page: ReadToolFileSystem.PageInput = {},
): Parameters<Tool.Snapshot["execute"]>[0] => ({
  sessionID,
  ...identity,
  call: { type: "tool-call", id, name: "read", input: { path: readPath, ...page } },
})

const writeAgents = (file: string, content: string) => Effect.promise(() => fs.writeFile(file, content))
const mkdir = (dir: string) => Effect.promise(() => fs.mkdir(dir, { recursive: true }))

// The instruction ledger reads only synthetic rows; they must match what full history shows the model.
const synthetics = (sessionID: Session.ID) =>
  Effect.gen(function* () {
    const store = yield* SessionStore.Service
    const { db } = yield* Database.Service
    const visible = (yield* store.context(sessionID)).filter((message) => message.type === "synthetic")
    expect(yield* SessionHistory.synthetics(db, sessionID)).toEqual(visible)
    return visible
  })

// Seed a prior synthetic message with an instruction dedup ledger, simulating a prior turn
// after the Location layer was reopened (in-memory set empty).
const seedSynthetic = (sessionID: Session.ID, paths: string[]) =>
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    yield* bus.publish(SessionEvent.Synthetic, {
      sessionID,
      text: `Instructions from: ${paths[0]}\nprior`,
      description: `Loaded ${paths[0]}`,
      metadata: { instruction: { paths } },
    })
  })

describe("SessionInstructions", () => {
  it.live("does not inject a project's AGENTS.md above a read until the project is trusted", () =>
    Effect.gen(function* () {
      const location = yield* Location.Service
      const dir = location.directory
      yield* mkdir(path.resolve(dir, "sub", "deep"))
      yield* writeAgents(path.resolve(dir, "sub", "AGENTS.md"), "sub-instructions")
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "deep", "file.txt"), "file content"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      yield* executeTool(registry, readCall(sessionID, "call-untrusted", "sub/deep/file.txt"))
      expect(yield* synthetics(sessionID)).toHaveLength(0)

      yield* trustLocation()
      yield* executeTool(registry, readCall(sessionID, "call-trusted", "sub/deep/file.txt"))
      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toContain("sub-instructions")
    }),
  )

  it.live("injects AGENTS.md files above a read, excludes the Location root, and dedups across reads", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      const rootPath = path.resolve(dir, "AGENTS.md")
      const subPath = path.resolve(dir, "sub", "AGENTS.md")
      const deepPath = path.resolve(dir, "sub", "deep", "AGENTS.md")
      const otherPath = path.resolve(dir, "sub", "other", "AGENTS.md")
      yield* mkdir(path.dirname(deepPath))
      yield* mkdir(path.dirname(otherPath))
      yield* writeAgents(rootPath, "root-instructions")
      yield* writeAgents(subPath, "sub-instructions")
      yield* writeAgents(deepPath, "deep-instructions")
      yield* writeAgents(otherPath, "other-instructions\nmore rules")
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "deep", "file.txt"), "file content"))
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "other", "file2.txt"), "file content 2"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      // A read deep under sub/ discovers deep and sub AGENTS.md, walking up to but
      // excluding the Location root (already supplied by core initial instructions).
      yield* executeTool(registry, readCall(sessionID, "call-deep", "sub/deep/file.txt"))

      const firstInjected = yield* synthetics(sessionID)
      expect(firstInjected).toHaveLength(1)
      expect(firstInjected[0]!.text).toBe(
        `Instructions from: ${deepPath}\ndeep-instructions\n\nInstructions from: ${subPath}\nsub-instructions`,
      )
      expect(firstInjected[0]!.description).toBe(
        `Loaded ${path.relative(dir, deepPath)}, ${path.relative(dir, subPath)}`,
      )
      // The synthetic's metadata carries the durable dedup ledger.
      expect(firstInjected[0]!.metadata).toEqual({ instruction: { paths: [deepPath, subPath] } })
      expect(firstInjected[0]!.text).not.toContain("root-instructions")

      // Neither a full nor a partial read adds an automatic copy of the file itself.
      const read = yield* executeTool(registry, readCall(sessionID, "call-direct", "sub/other/AGENTS.md"))
      expect(read.content?.[0]).toMatchObject({ type: "text", text: expect.stringContaining("more rules") })
      const partial = yield* executeTool(
        registry,
        readCall(sessionID, "call-partial", "sub/other/AGENTS.md", { limit: 1 }),
      )
      expect(partial.metadata).toEqual({ truncated: true })
      expect(yield* synthetics(sessionID)).toHaveLength(1)

      // A sibling read under sub/other discovers only the new AGENTS.md; sub is already
      // injected for this session so it is not re-emitted, and the root is still excluded.
      yield* executeTool(registry, readCall(sessionID, "call-other", "sub/other/file2.txt"))

      const secondInjected = yield* synthetics(sessionID)
      expect(secondInjected).toHaveLength(2)
      expect(secondInjected[1]!.text).toBe(`Instructions from: ${otherPath}\nother-instructions\nmore rules`)
      expect(secondInjected[1]!.description).toBe(`Loaded ${path.relative(dir, otherPath)}`)
      expect(secondInjected[1]!.metadata).toEqual({ instruction: { paths: [otherPath] } })
      expect(secondInjected.some((message) => message.text.includes("root-instructions"))).toBe(false)
    }),
  )

  // A folder outside the project, created for one test and removed after it, to link into the project.
  const withOutsideDir = <A, E, R>(use: (outsideDir: string) => Effect.Effect<A, E, R>) =>
    Effect.acquireUseRelease(
      Effect.promise(() => fs.mkdtemp(path.join(os.tmpdir(), "rules-outside-"))),
      use,
      (outsideDir) => Effect.promise(() => fs.rm(outsideDir, { recursive: true, force: true })),
    )

  it.live("a project rule is not injected for a file reached through a link out of the project", () =>
    withOutsideDir((outsideDir) =>
      Effect.gen(function* () {
        const location = yield* Location.Service
        const dir = location.directory
        yield* Effect.promise(() => fs.writeFile(path.join(outsideDir, "secret.ts"), "export const key = 1\n"))
        yield* mkdir(path.join(dir, ".yukioshi", "rules"))
        yield* writeAgents(path.join(dir, ".yukioshi", "rules", "ts.md"), "---\npaths: ['**/*.ts']\n---\nproject-rule\n")
        yield* Effect.promise(() => fs.symlink(path.join(outsideDir, "secret.ts"), path.join(dir, "link.ts")))

        const session = yield* Session.Service
        const registry = yield* Tool.Service
        const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
        yield* executeTool(registry, readCall(sessionID, "call-link", "link.ts")).pipe(Effect.ignore)

        expect((yield* synthetics(sessionID)).some((message) => message.text.includes("project-rule"))).toBe(false)
      }),
    ),
  )

  it.live("a rule file too large to be guidance is skipped, and a folder of many rules is capped", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      yield* mkdir(path.join(dir, ".yukioshi", "rules"))
      yield* writeAgents(
        path.join(dir, ".yukioshi", "rules", "huge.md"),
        `---\npaths: ["*.ts"]\n---\nhuge-rule ${"x".repeat(40 * 1024)}\n`,
      )
      for (let index = 0; index < 40; index++)
        yield* writeAgents(
          path.join(dir, ".yukioshi", "rules", `rule-${String(index).padStart(2, "0")}.md`),
          `---\npaths: ["*.ts"]\n---\nrule-${index}\n`,
        )
      yield* writeAgents(path.join(dir, "x.ts"), "export {}")

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
      yield* executeTool(registry, readCall(sessionID, "call-x", "x.ts"))

      const injected = yield* synthetics(sessionID)
      const text = injected.map((message) => message.text).join("\n")
      expect(text).not.toContain("huge-rule")
      expect(text).toContain("rule-0")
      expect(text).not.toContain("rule-39")
    }),
  )

  it.live("a rule is injected once when two reads of matching files run at the same time", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      yield* mkdir(path.join(dir, ".yukioshi", "rules"))
      yield* writeAgents(path.join(dir, ".yukioshi", "rules", "ts.md"), "---\npaths: ['*.ts']\n---\nonce-rule\n")
      yield* writeAgents(path.join(dir, "a.ts"), "export const a = 1\n")
      yield* writeAgents(path.join(dir, "b.ts"), "export const b = 1\n")

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
      yield* Effect.all(
        [
          executeTool(registry, readCall(sessionID, "call-a", "a.ts")),
          executeTool(registry, readCall(sessionID, "call-b", "b.ts")),
        ],
        { concurrency: "unbounded" },
      )

      const injected = yield* synthetics(sessionID)
      expect(injected.filter((message) => message.text.includes("once-rule"))).toHaveLength(1)
    }),
  )

  it.live("a rules folder that is a link out of the project loads nothing", () =>
    withOutsideDir((outsideDir) =>
      Effect.gen(function* () {
        yield* trustLocation()
        const location = yield* Location.Service
        const dir = location.directory
        yield* writeAgents(path.join(outsideDir, "linked.md"), "---\npaths: ['**/*.ts']\n---\nlinked-rule\n")
        yield* mkdir(path.join(dir, ".yukioshi"))
        yield* Effect.promise(() => fs.symlink(outsideDir, path.join(dir, ".yukioshi", "rules")))
        yield* writeAgents(path.join(dir, "a.ts"), "export const a = 1\n")

        const session = yield* Session.Service
        const registry = yield* Tool.Service
        const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
        yield* executeTool(registry, readCall(sessionID, "call-a", "a.ts"))

        expect((yield* synthetics(sessionID)).some((message) => message.text.includes("linked-rule"))).toBe(false)
      }),
    ),
  )

  it.live("falls back to CLAUDE.md above a read where a directory has no AGENTS.md", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      const subAgents = path.resolve(dir, "sub", "AGENTS.md")
      const deepClaude = path.resolve(dir, "sub", "deep", "CLAUDE.md")
      yield* mkdir(path.resolve(dir, "sub", "deep"))
      yield* writeAgents(subAgents, "sub-agents")
      yield* writeAgents(path.resolve(dir, "sub", "CLAUDE.md"), "sub-claude")
      yield* writeAgents(deepClaude, "deep-claude")
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "deep", "file.txt"), "content"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
      yield* executeTool(registry, readCall(sessionID, "call-deep", "sub/deep/file.txt"))

      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toBe(
        `Instructions from: ${deepClaude}\ndeep-claude\n\nInstructions from: ${subAgents}\nsub-agents`,
      )
    }),
  )

  it.live("injects a newly created AGENTS.md in a directory where CLAUDE.md was previously injected", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      const subClaude = path.resolve(dir, "sub", "CLAUDE.md")
      const subAgents = path.resolve(dir, "sub", "AGENTS.md")
      yield* mkdir(path.resolve(dir, "sub"))
      yield* writeAgents(subClaude, "sub-claude")
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "a.txt"), "a"))
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "b.txt"), "b"))
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "c.txt"), "c"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      yield* executeTool(registry, readCall(sessionID, "call-claude", "sub/a.txt"))
      const first = yield* synthetics(sessionID)
      expect(first).toHaveLength(1)
      expect(first[0]!.text).toBe(`Instructions from: ${subClaude}\nsub-claude`)

      yield* writeAgents(subAgents, "sub-agents")
      yield* executeTool(registry, readCall(sessionID, "call-agents", "sub/b.txt"))
      const second = yield* synthetics(sessionID)
      expect(second).toHaveLength(2)
      expect(second[1]!.text).toBe(`Instructions from: ${subAgents}\nsub-agents`)
      expect(second[1]!.metadata).toEqual({ instruction: { paths: [subAgents] } })

      // Once AGENTS.md (index 0) is injected, later reads in sub/ skip probing cleanly.
      yield* executeTool(registry, readCall(sessionID, "call-again", "sub/c.txt"))
      expect(yield* synthetics(sessionID)).toHaveLength(2)
    }),
  )

  it.live("does not re-inject paths already recorded in durable session history", () =>
    Effect.gen(function* () {
      const location = yield* Location.Service
      const dir = location.directory
      const rootPath = path.resolve(dir, "AGENTS.md")
      const subPath = path.resolve(dir, "sub", "AGENTS.md")
      yield* mkdir(path.resolve(dir, "sub"))
      yield* writeAgents(rootPath, "root-instructions")
      yield* writeAgents(subPath, "sub-instructions")
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "file.txt"), "content"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      // Seed the durable history with a prior synthetic that already claims sub's AGENTS.md
      // via the instruction metadata ledger.
      yield* seedSynthetic(sessionID, [subPath])
      expect(yield* synthetics(sessionID)).toHaveLength(1)

      yield* executeTool(registry, readCall(sessionID, "call-sub", "sub/file.txt"))

      // The durable claim on the prior synthetic prevents re-injection; no new synthetic.
      expect(yield* synthetics(sessionID)).toHaveLength(1)
    }),
  )

  it.live(
    "discovers AGENTS.md on a directory listing, including the listed directory's own, and dedups with a later file read",
    () =>
      Effect.gen(function* () {
        yield* trustLocation()
        const location = yield* Location.Service
        const dir = location.directory
        const rootPath = path.resolve(dir, "AGENTS.md")
        const pkgPath = path.resolve(dir, "packages", "foo", "AGENTS.md")
        yield* mkdir(path.resolve(dir, "packages", "foo"))
        yield* writeAgents(rootPath, "root-instructions")
        yield* writeAgents(pkgPath, "pkg-instructions")
        yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "packages", "foo", "file.txt"), "content"))

        const session = yield* Session.Service
        const registry = yield* Tool.Service
        const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

        // Listing packages/foo/ discovers its own AGENTS.md, walking up to but excluding
        // the Location root (already supplied by core initial instructions).
        yield* executeTool(registry, readCall(sessionID, "call-list", "packages/foo"))

        const firstInjected = yield* synthetics(sessionID)
        expect(firstInjected).toHaveLength(1)
        expect(firstInjected[0]!.text).toBe(`Instructions from: ${pkgPath}\npkg-instructions`)
        expect(firstInjected[0]!.description).toBe(`Loaded ${path.relative(dir, pkgPath)}`)
        expect(firstInjected[0]!.metadata).toEqual({ instruction: { paths: [pkgPath] } })
        expect(firstInjected[0]!.text).not.toContain("root-instructions")

        // A subsequent file read under the listed directory is a dedup: pkg's AGENTS.md is
        // already injected for this session, so nothing new is emitted.
        yield* executeTool(registry, readCall(sessionID, "call-file", "packages/foo/file.txt"))

        expect(yield* synthetics(sessionID)).toHaveLength(1)
      }),
  )

  it.live("re-injects nested instructions dropped from history by compaction", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      const subPath = path.resolve(dir, "sub", "AGENTS.md")
      yield* mkdir(path.resolve(dir, "sub"))
      yield* writeAgents(path.resolve(dir, "AGENTS.md"), "root-instructions")
      yield* writeAgents(subPath, "sub-instructions")
      yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "file.txt"), "content"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const bus = yield* Bus.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      yield* executeTool(registry, readCall(sessionID, "call-before", "sub/file.txt"))
      expect(yield* synthetics(sessionID)).toHaveLength(1)

      // A completed compaction truncates model-visible history at its boundary, dropping
      // the synthetic that carried sub's instructions.
      yield* bus.publish(SessionEvent.Compaction.Started, { sessionID, reason: "manual" })
      yield* bus.publish(SessionEvent.Compaction.Ended, { sessionID, reason: "manual", text: "summary" })
      expect(yield* synthetics(sessionID)).toHaveLength(0)

      // The model no longer has the rules, so the next read under the subtree must
      // re-inject them rather than trusting a stale in-memory claim.
      yield* executeTool(registry, readCall(sessionID, "call-after", "sub/file.txt"))
      expect(yield* synthetics(sessionID)).toHaveLength(1)
    }),
  )

  it.live("listing the Location root directory injects no instructions", () =>
    Effect.gen(function* () {
      const location = yield* Location.Service
      const dir = location.directory
      const rootPath = path.resolve(dir, "AGENTS.md")
      const subPath = path.resolve(dir, "sub", "AGENTS.md")
      yield* mkdir(path.resolve(dir, "sub"))
      yield* writeAgents(rootPath, "root-instructions")
      yield* writeAgents(subPath, "sub-instructions")

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      // The walk starts and stops at the Location root: the root AGENTS.md is searched but
      // dropped by the dirname filter, and up() only walks upward so nested dirs are unseen.
      yield* executeTool(registry, readCall(sessionID, "call-root-list", "."))

      expect(yield* synthetics(sessionID)).toHaveLength(0)
    }),
  )

  test("toLLMMessages does not forward synthetic metadata to the provider", () => {
    const created = DateTime.makeUnsafe(0)
    const model = Model.Ref.make({ id: Model.ID.make("model"), providerID: Provider.ID.make("provider") })
    const synthetic = SessionMessage.Synthetic.make({
      id: SessionMessage.ID.make("msg_synthetic"),
      type: "synthetic",
      text: "Instructions from: /repo/sub/AGENTS.md\ncontent",
      description: "Loaded /repo/sub/AGENTS.md",
      metadata: { instruction: { paths: ["/repo/sub/AGENTS.md"] } },
      time: { created },
    })
    const messages = toLLMMessages([synthetic], model)
    expect(messages).toHaveLength(1)
    expect(messages[0]!.role).toBe("user")
    expect(messages[0]!.content).toEqual([{ type: "text", text: "Instructions from: /repo/sub/AGENTS.md\ncontent" }])
  })

  it.live("discovers and injects AGENTS.md walking upward on a paired Windows machine", () =>
    Effect.gen(function* () {
      const locationService = yield* Location.Service
      const machines = yield* Machines.Service
      const id = yield* machines.add("win")
      const worker = yield* makeWorker({ connect: (connection) => machines.connect(id, connection) }, undefined, {
        os: "win32",
        home: "C:\\Users\\worker",
        shell: "pwsh",
      })
      yield* worker.restore
      const machine = yield* machines.get(id)
      yield* machine.files.write("C:\\AGENTS.md", bytes("drive-root"))
      yield* machine.files.write("C:\\repo\\AGENTS.md", bytes("repo-rules"))
      yield* machine.files.write("C:\\repo\\sub\\AGENTS.md", bytes("sub-rules"))
      yield* machine.files.write("C:\\repo\\sub\\CLAUDE.md", bytes("sub-claude"))
      yield* machine.files.write("C:\\repo\\sub\\file.ts", bytes("export const ok = true\n"))
      yield* machine.files.write("C:\\repo\\other\\AGENTS.md", bytes("other-rules"))
      yield* machine.files.write("C:\\repo\\other\\file2.ts", bytes("export const two = 2\n"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({
        location: Location.Ref.make({ directory: locationService.directory }),
      })).id

      const read = yield* executeTool(registry, readCall(sessionID, "call-win", "win:C:\\repo\\sub\\file.ts"))
      expect(read.status).toBe("completed")

      const first = yield* synthetics(sessionID)
      expect(first).toHaveLength(1)
      expect(first[0]!.text).toBe(
        [
          "Instructions from: win:C:\\repo\\sub\\AGENTS.md\nsub-rules",
          "Instructions from: win:C:\\repo\\AGENTS.md\nrepo-rules",
          "Instructions from: win:C:\\AGENTS.md\ndrive-root",
        ].join("\n\n"),
      )
      expect(first[0]!.metadata).toEqual({
        instruction: {
          paths: ["win:C:\\repo\\sub\\AGENTS.md", "win:C:\\repo\\AGENTS.md", "win:C:\\AGENTS.md"],
        },
      })
      expect(first[0]!.text).not.toContain("sub-claude")

      // Direct read of AGENTS.md on the Windows machine does not re-inject itself.
      yield* executeTool(registry, readCall(sessionID, "call-win-self", "win:C:\\repo\\other\\AGENTS.md"))
      expect(yield* synthetics(sessionID)).toHaveLength(1)

      // Sibling read injects only the new other/AGENTS.md; already-injected repo and drive-root dirs are
      // skipped before issuing any WAN read RPCs.
      worker.received.length = 0
      yield* executeTool(registry, readCall(sessionID, "call-win-other", "win:C:\\repo\\other\\file2.ts"))
      const second = yield* synthetics(sessionID)
      expect(second).toHaveLength(2)
      expect(second[1]!.text).toBe("Instructions from: win:C:\\repo\\other\\AGENTS.md\nother-rules")
      const probed = worker.received.flatMap((msg) => (msg.type === "fs" && msg.call === "read" ? [msg.path] : []))
      expect(probed).not.toContain("C:\\repo\\AGENTS.md")
      expect(probed).not.toContain("C:\\AGENTS.md")
    }),
  )

  it.live("normalizes Windows drive-letter case for dedupe and walks Windows UNC paths", () =>
    Effect.gen(function* () {
      const locationService = yield* Location.Service
      const machines = yield* Machines.Service
      const id = yield* machines.add("win-case")
      const worker = yield* makeWorker({ connect: (connection) => machines.connect(id, connection) }, undefined, {
        os: "win32",
        home: "C:\\Users\\worker",
        shell: "pwsh",
      })
      yield* worker.restore
      const machine = yield* machines.get(id)
      // Seed both drive spellings (modeling case-insensitive NTFS) and a UNC share tree.
      yield* machine.files.write("c:\\repo\\AGENTS.md", bytes("repo-rules"))
      yield* machine.files.write("C:\\repo\\AGENTS.md", bytes("repo-rules"))
      yield* machine.files.write("c:\\repo\\sub\\file.ts", bytes("a\n"))
      yield* machine.files.write("C:\\repo\\other\\file2.ts", bytes("b\n"))
      yield* machine.files.write("\\\\server\\share\\AGENTS.md", bytes("share-root"))
      yield* machine.files.write("\\\\server\\share\\repo\\AGENTS.md", bytes("share-repo"))
      yield* machine.files.write("\\\\server\\share\\repo\\sub\\file.ts", bytes("c\n"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({
        location: Location.Ref.make({ directory: locationService.directory }),
      })).id

      yield* executeTool(registry, readCall(sessionID, "call-lower", "win-case:c:\\repo\\sub\\file.ts"))
      expect(yield* synthetics(sessionID)).toHaveLength(1)

      // Uppercase C: matches lowercase c: in the ledger without re-reading or re-injecting.
      worker.received.length = 0
      yield* executeTool(registry, readCall(sessionID, "call-upper", "win-case:C:\\repo\\other\\file2.ts"))
      expect(yield* synthetics(sessionID)).toHaveLength(1)
      const probed = worker.received.flatMap((msg) => (msg.type === "fs" && msg.call === "read" ? [msg.path] : []))
      expect(probed).not.toContain("C:\\repo\\AGENTS.md")

      // UNC share path walks up to \\server\share\ cleanly.
      yield* executeTool(registry, readCall(sessionID, "call-unc", "win-case:\\\\server\\share\\repo\\sub\\file.ts"))
      const afterUnc = yield* synthetics(sessionID)
      expect(afterUnc).toHaveLength(2)
      expect(afterUnc[1]!.text).toBe(
        [
          "Instructions from: win-case:\\\\server\\share\\repo\\AGENTS.md\nshare-repo",
          "Instructions from: win-case:\\\\server\\share\\AGENTS.md\nshare-root",
        ].join("\n\n"),
      )
    }),
  )

  it.live(
    "does not re-inject the Location root AGENTS.md when reading a local file while cwd is on a paired machine",
    () =>
      Effect.gen(function* () {
        yield* trustLocation()
        const locationService = yield* Location.Service
        const dir = locationService.directory
        const rootPath = path.resolve(dir, "AGENTS.md")
        const subPath = path.resolve(dir, "sub", "AGENTS.md")
        yield* mkdir(path.dirname(subPath))
        yield* writeAgents(rootPath, "local-root-rules")
        yield* writeAgents(subPath, "local-sub-rules")
        yield* Effect.promise(() => fs.writeFile(path.resolve(dir, "sub", "file.txt"), "local\n"))

        const machines = yield* Machines.Service
        const id = yield* machines.add("remote-cwd")
        const worker = yield* makeWorker({ connect: (connection) => machines.connect(id, connection) }, undefined, {
          os: "linux",
          home: "/home/worker",
        })
        yield* worker.restore
        const machine = yield* machines.get(id)

        const session = yield* Session.Service
        const registry = yield* Tool.Service
        const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

        yield* executeTool(
          registry,
          readCall(sessionID, "call-local-with-remote-cwd", `local:${path.resolve(dir, "sub", "file.txt")}`),
        ).pipe(
          Effect.provideService(Environment.CurrentWorkingDirectory, {
            absolute: AbsolutePath.make("/home/worker/x"),
            environment: machine,
          }),
        )

        const injected = yield* synthetics(sessionID)
        expect(injected).toHaveLength(1)
        expect(injected[0]!.text).toBe(`Instructions from: ${subPath}\nlocal-sub-rules`)
        expect(injected[0]!.text).not.toContain("local-root-rules")
      }),
  )

  it.live("discovers AGENTS.md on a paired POSIX machine and stops exclusive of a matching machine cwd", () =>
    Effect.gen(function* () {
      const locationService = yield* Location.Service
      const machines = yield* Machines.Service
      const id = yield* machines.add("pro")
      const worker = yield* makeWorker({ connect: (connection) => machines.connect(id, connection) }, undefined, {
        os: "linux",
        home: "/home/worker",
      })
      yield* worker.restore
      const machine = yield* machines.get(id)
      yield* machine.files.write("/home/worker/code/yukioshi/AGENTS.md", bytes("yukioshi-root"))
      yield* machine.files.write("/home/worker/code/yukioshi/packages/app/CLAUDE.md", bytes("app-claude"))
      yield* machine.files.write("/home/worker/code/yukioshi/packages/app/src/foo.tsx", bytes("export const x = 1\n"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service

      // Without a cwd on pro, walks all ancestors on pro and injects both app/CLAUDE.md and yukioshi/AGENTS.md.
      const s1 = (yield* session.create({ location: Location.Ref.make({ directory: locationService.directory }) })).id
      yield* executeTool(registry, readCall(s1, "call-pro", "pro:~/code/yukioshi/packages/app/src/foo.tsx"))
      const injected1 = yield* synthetics(s1)
      expect(injected1).toHaveLength(1)
      expect(injected1[0]!.text).toBe(
        [
          "Instructions from: pro:/home/worker/code/yukioshi/packages/app/CLAUDE.md\napp-claude",
          "Instructions from: pro:/home/worker/code/yukioshi/AGENTS.md\nyukioshi-root",
        ].join("\n\n"),
      )

      // With CurrentWorkingDirectory set to pro:/home/worker/code/yukioshi, stops exclusive of that cwd.
      const s2 = (yield* session.create({ location: Location.Ref.make({ directory: locationService.directory }) })).id
      yield* executeTool(registry, readCall(s2, "call-pro-cwd", "packages/app/src/foo.tsx")).pipe(
        Effect.provideService(Environment.CurrentWorkingDirectory, {
          absolute: AbsolutePath.make("/home/worker/code/yukioshi"),
          environment: machine,
        }),
      )
      const injected2 = yield* synthetics(s2)
      expect(injected2).toHaveLength(1)
      expect(injected2[0]!.text).toBe(
        "Instructions from: pro:/home/worker/code/yukioshi/packages/app/CLAUDE.md\napp-claude",
      )
    }),
  )

  it.live("stops at the paired machine's home directory and never loads /AGENTS.md outside home", () =>
    Effect.gen(function* () {
      const locationService = yield* Location.Service
      const machines = yield* Machines.Service
      const id = yield* machines.add("home-bound")
      const worker = yield* makeWorker({ connect: (connection) => machines.connect(id, connection) }, undefined, {
        os: "linux",
        home: "/home/worker",
      })
      yield* worker.restore
      const machine = yield* machines.get(id)
      yield* machine.files.write("/AGENTS.md", bytes("root-outside-home"))
      yield* machine.files.write("/home/AGENTS.md", bytes("parent-outside-home"))
      yield* machine.files.write("/home/worker/AGENTS.md", bytes("home-rules"))
      yield* machine.files.write("/home/worker/code/app/AGENTS.md", bytes("app-rules"))
      yield* machine.files.write("/home/worker/code/app/file.ts", bytes("export const x = 1\n"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({
        location: Location.Ref.make({ directory: locationService.directory }),
      })).id

      worker.received.length = 0
      yield* executeTool(registry, readCall(sessionID, "call-home-bound", "home-bound:~/code/app/file.ts"))

      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toBe(
        [
          "Instructions from: home-bound:/home/worker/code/app/AGENTS.md\napp-rules",
          "Instructions from: home-bound:/home/worker/AGENTS.md\nhome-rules",
        ].join("\n\n"),
      )
      expect(injected[0]!.text).not.toContain("root-outside-home")
      expect(injected[0]!.text).not.toContain("parent-outside-home")
      const probed = worker.received.flatMap((msg) => (msg.type === "fs" && msg.call === "read" ? [msg.path] : []))
      expect(probed).not.toContain("/AGENTS.md")
      expect(probed).not.toContain("/home/AGENTS.md")
    }),
  )

  it.live("stops at the paired machine's home directory even when cwd is elsewhere on that same machine", () =>
    Effect.gen(function* () {
      const locationService = yield* Location.Service
      const machines = yield* Machines.Service
      const id = yield* machines.add("home-cwd-bound")
      const worker = yield* makeWorker({ connect: (connection) => machines.connect(id, connection) }, undefined, {
        os: "linux",
        home: "/home/worker",
      })
      yield* worker.restore
      const machine = yield* machines.get(id)
      yield* machine.files.write("/AGENTS.md", bytes("root-outside-home"))
      yield* machine.files.write("/home/AGENTS.md", bytes("parent-outside-home"))
      yield* machine.files.write("/home/worker/AGENTS.md", bytes("home-rules"))
      yield* machine.files.write("/home/worker/code/other/AGENTS.md", bytes("other-rules"))
      yield* machine.files.write("/home/worker/code/other/file.ts", bytes("export const x = 1\n"))
      yield* machine.files.write("/srv/work/app/AGENTS.md", bytes("cwd-rules"))

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({
        location: Location.Ref.make({ directory: locationService.directory }),
      })).id

      worker.received.length = 0
      yield* executeTool(
        registry,
        readCall(sessionID, "call-home-with-cwd", "home-cwd-bound:~/code/other/file.ts"),
      ).pipe(
        Effect.provideService(Environment.CurrentWorkingDirectory, {
          absolute: AbsolutePath.make("/srv/work/app"),
          environment: machine,
        }),
      )

      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toBe(
        [
          "Instructions from: home-cwd-bound:/home/worker/code/other/AGENTS.md\nother-rules",
          "Instructions from: home-cwd-bound:/home/worker/AGENTS.md\nhome-rules",
        ].join("\n\n"),
      )
      expect(injected[0]!.text).not.toContain("root-outside-home")
      expect(injected[0]!.text).not.toContain("parent-outside-home")
      const probed = worker.received.flatMap((msg) => (msg.type === "fs" && msg.call === "read" ? [msg.path] : []))
      expect(probed).not.toContain("/AGENTS.md")
      expect(probed).not.toContain("/home/AGENTS.md")
    }),
  )

  testEffect(Layer.empty).live(
    "bounds local project reads at the Location root even when cwd moved outside the project",
    () =>
      withTempDir((tmp) =>
        Effect.gen(function* () {
          const repoDir = AbsolutePath.make(path.resolve(tmp.path, "repo"))
          const scratchDir = AbsolutePath.make(path.resolve(tmp.path, "scratch"))
          const abovePath = path.resolve(tmp.path, "AGENTS.md")
          const rootPath = path.resolve(repoDir, "AGENTS.md")
          const subPath = path.resolve(repoDir, "sub", "AGENTS.md")
          const filePath = path.resolve(repoDir, "sub", "file.txt")
          yield* mkdir(path.dirname(subPath))
          yield* mkdir(scratchDir)
          yield* trustFolder(repoDir)
          yield* writeAgents(abovePath, "above-location-rules")
          yield* writeAgents(rootPath, "location-root-rules")
          yield* writeAgents(subPath, "sub-rules")
          yield* Effect.promise(() => fs.writeFile(filePath, "content\n"))

          const localLayer = AppNodeBuilder.build(
            LayerNode.group([
              Database.node,
              Bus.node,
              SessionProjector.node,
              SessionStore.node,
              Session.node,
              Location.node,
              Environment.node,
              FSUtil.node,
              FileAccess.node,
              readToolNode,
              Tool.node,
              PluginHooks.node,
              SessionInstructions.node,
              Skill.node,
              Global.node,
              Image.node,
            ]),
            [
              Project.node.replace(globalProjectNode),
              SessionExecution.node.replace(SessionExecution.noopLayer),
              Location.node.replace(
                Layer.succeed(
                  Location.Service,
                  Location.Service.of(location(Location.Ref.make({ directory: repoDir }))),
                ),
              ),
              Permission.node.replace(permission),
              Config.node.replace(config),
              LSP.node.replace(lspStandIn),
              Image.node.replace(imageLayer),
            ],
          )

          yield* Effect.gen(function* () {
            const environment = yield* Environment.Service
            const session = yield* Session.Service
            const registry = yield* Tool.Service
            const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: repoDir }) })).id

            yield* executeTool(registry, readCall(sessionID, "call-local-moved-cwd", filePath)).pipe(
              Effect.provideService(Environment.CurrentWorkingDirectory, {
                absolute: scratchDir,
                environment,
              }),
            )

            const injected = yield* synthetics(sessionID)
            expect(injected).toHaveLength(1)
            expect(injected[0]!.text).toBe(`Instructions from: ${subPath}\nsub-rules`)
            expect(injected[0]!.text).not.toContain("location-root-rules")
            expect(injected[0]!.text).not.toContain("above-location-rules")
          }).pipe(Effect.provide(localLayer))
        }),
      ),
  )

  testEffect(Layer.empty).live(
    "discovers subdirectory AGENTS.md on a wrk_ workspace Location without touching host disk",
    () => {
      const workspaceID = Workspace.ID.make("wrk_read_instr")
      const workspaceEnv = Environment.workspace(workspaceID, Environment.makeMemoryDriver())
      const wrkLayer = AppNodeBuilder.build(
        LayerNode.group([
          Database.node,
          Bus.node,
          SessionProjector.node,
          SessionStore.node,
          Session.node,
          Location.node,
          Environment.node,
          FSUtil.node,
          FileAccess.node,
          readToolNode,
          Tool.node,
          PluginHooks.node,
          SessionInstructions.node,
          Skill.node,
          Global.node,
          Image.node,
        ]),
        [
          Project.node.replace(globalProjectNode),
          SessionExecution.node.replace(SessionExecution.noopLayer),
          Environment.node.replace(Layer.succeed(Environment.Service, workspaceEnv)),
          Location.node.replace(
            Layer.succeed(
              Location.Service,
              Location.Service.of(location({ directory: AbsolutePath.make("/workspace"), workspaceID })),
            ),
          ),
          Permission.node.replace(permission),
          Config.node.replace(config),
          LSP.node.replace(lspStandIn),
          Image.node.replace(imageLayer),
        ],
      )
      return Effect.gen(function* () {
        yield* workspaceEnv.files.write("/workspace/AGENTS.md", bytes("workspace-root"))
        yield* workspaceEnv.files.write("/workspace/sub/AGENTS.md", bytes("workspace-sub"))
        yield* workspaceEnv.files.write("/workspace/sub/file.ts", bytes("export const ok = true\n"))

        const session = yield* Session.Service
        const registry = yield* Tool.Service
        const sessionID = (yield* session.create({
          location: Location.Ref.make({ directory: AbsolutePath.make("/workspace"), workspaceID }),
        })).id

        yield* executeTool(registry, readCall(sessionID, "call-wrk", "sub/file.ts"))
        const injected = yield* synthetics(sessionID)
        expect(injected).toHaveLength(1)
        expect(injected[0]!.text).toBe("Instructions from: /workspace/sub/AGENTS.md\nworkspace-sub")
        expect(injected[0]!.description).toBe("Loaded sub/AGENTS.md")
      }).pipe(Effect.provide(wrkLayer))
    },
  )
})

describe("SessionInstructions path-scoped rules", () => {
  it.live("injects a project rule once per session, only on a read that matches its paths", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      const rulePath = path.resolve(dir, ".yukioshi", "rules", "ts.md")
      yield* mkdir(path.dirname(rulePath))
      yield* writeAgents(rulePath, `---\npaths: ["src/**/*.ts"]\n---\nUse strict types.\n`)
      yield* mkdir(path.resolve(dir, "src", "deep"))
      yield* writeAgents(path.resolve(dir, "src", "deep", "a.ts"), "export {}")
      yield* writeAgents(path.resolve(dir, "src", "b.ts"), "export {}")
      yield* writeAgents(path.resolve(dir, "notes.md"), "# notes")

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id

      yield* executeTool(registry, readCall(sessionID, "call-notes", "notes.md"))
      expect(yield* synthetics(sessionID)).toHaveLength(0)

      yield* executeTool(registry, readCall(sessionID, "call-deep", "src/deep/a.ts"))
      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toBe(`Instructions from: ${rulePath}\nUse strict types.`)
      expect(injected[0]!.metadata).toEqual({ instruction: { paths: [rulePath] } })

      // The same session does not get the rule again on a later matching read.
      yield* executeTool(registry, readCall(sessionID, "call-b", "src/b.ts"))
      expect(yield* synthetics(sessionID)).toHaveLength(1)
    }),
  )

  it.live("does not inject a project rule that is a link to a file outside the project", () =>
    Effect.gen(function* () {
      yield* trustLocation()
      const location = yield* Location.Service
      const dir = location.directory
      const outside = path.resolve(dir, "..", `outside-rule-${process.pid}-${Date.now()}.md`)
      const linked = path.resolve(dir, ".yukioshi", "rules", "linked.md")
      yield* mkdir(path.dirname(linked))
      yield* writeAgents(outside, `---\npaths: ["**/*.ts"]\n---\nsecret rule\n`)
      yield* Effect.promise(() => fs.symlink(outside, linked))
      // A real rule beside the link proves the rules folder is read, so the link is the only reason for silence.
      yield* writeAgents(
        path.resolve(dir, ".yukioshi", "rules", "inside.md"),
        `---\npaths: ["*.ts"]\n---\ninside rule\n`,
      )
      yield* writeAgents(path.resolve(dir, "x.ts"), "export {}")

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
      yield* executeTool(registry, readCall(sessionID, "call-x", "x.ts")).pipe(
        Effect.ensuring(Effect.promise(() => fs.rm(outside, { force: true }))),
      )

      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toBe(
        `Instructions from: ${path.resolve(dir, ".yukioshi", "rules", "inside.md")}\ninside rule`,
      )
    }),
  )

  it.live("injects a rule from the user's config rules folder for a matching read", () =>
    Effect.gen(function* () {
      const location = yield* Location.Service
      const global = yield* Global.Service
      const dir = location.directory
      const rulesDir = path.resolve(global.config, "rules")
      const userRule = path.resolve(rulesDir, "docs.md")
      yield* mkdir(rulesDir)
      yield* writeAgents(userRule, `---\npaths: ["**/*.md"]\n---\nWrite short sentences.\n`)
      yield* writeAgents(path.resolve(dir, "readme.md"), "# readme")

      const session = yield* Session.Service
      const registry = yield* Tool.Service
      const sessionID = (yield* session.create({ location: Location.Ref.make({ directory: dir }) })).id
      yield* executeTool(registry, readCall(sessionID, "call-readme", "readme.md")).pipe(
        Effect.ensuring(Effect.promise(() => fs.rm(rulesDir, { recursive: true, force: true }))),
      )

      const injected = yield* synthetics(sessionID)
      expect(injected).toHaveLength(1)
      expect(injected[0]!.text).toBe(`Instructions from: ${userRule}\nWrite short sentences.`)
    }),
  )
})
