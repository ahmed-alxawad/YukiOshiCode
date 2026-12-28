// The cases the released versions' own tests refuse for a project that is not trusted (tighten-only,
// tighten-only-deny, agent-frontmatter and the tool registry), against this loader.
import fs from "node:fs/promises"
import path from "node:path"
import { describe, expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Agent } from "@yukioshi/core/agent"
import { Budget } from "@yukioshi/core/budget"
import { Bus } from "@yukioshi/core/bus"
import { Config } from "@yukioshi/core/config"
import { ConfigAgentPlugin } from "@yukioshi/core/config/plugin/agent"
import { ConfigPluginSource } from "@yukioshi/core/config/plugin/source"
import { Credential } from "@yukioshi/core/credential"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Watcher } from "@yukioshi/core/filesystem/watcher"
import { Flag } from "@yukioshi/core/flag"
import { FlagResolve } from "@yukioshi/core/flag/resolve"
import { Location } from "@yukioshi/core/location"
import { PermissionPolicy } from "@yukioshi/core/permission/policy"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { AbsolutePath } from "@yukioshi/core/schema"
import { WellKnown } from "@yukioshi/core/wellknown"
import type { Entry, Info } from "@yukioshi/schema/config"
import { Permission } from "@yukioshi/schema/permission"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { emptyCredentialNode, emptyWellknownNode } from "../fixture/config-nodes"
import { location } from "../fixture/location"
import { tmpdirScoped } from "../fixture/tmpdir"
import { testEffect } from "../lib/effect"
import { agentHost, host } from "../plugin/host"

const it = testEffect(Layer.empty)

type Files = Record<string, string>

const write = (root: string, files: Files) =>
  Effect.promise(() =>
    Promise.all(
      Object.entries(files).map(async ([name, content]) => {
        await fs.mkdir(path.dirname(path.join(root, name)), { recursive: true })
        await fs.writeFile(path.join(root, name), content)
      }),
    ),
  )

// A project and the user's own config folder, loaded through the real loader and the agent and plugin readers.
const load = (input: {
  global?: object
  project?: object
  inline?: object
  files?: Files
  trusted?: boolean
  /** Rules an agent has before the config is read, as built-in agents do. */
  builtin?: Permission.Ruleset
}) =>
  Effect.gen(function* () {
    const tmp = yield* tmpdirScoped()
    const project = path.join(tmp.path, "project")
    const data = path.join(tmp.path, "data")
    yield* write(tmp.path, { "data/config/opencode.json": JSON.stringify(input.global ?? {}) })
    yield* write(project, {
      ...(input.project ? { "opencode.json": JSON.stringify(input.project) } : {}),
      ...input.files,
    })
    if (input.trusted)
      yield* Effect.promise(async () =>
        ProjectTrust.grant(await ProjectTrust.canonical(project), path.join(data, "state")),
      )
    return yield* Effect.gen(function* () {
      const entries: readonly Entry[] = yield* (yield* Config.Service).entries()
      const operations = yield* (yield* ConfigPluginSource.Service).operations()
      const agents = yield* Agent.Service
      if (input.builtin)
        yield* agents.transform((editor) =>
          editor.update(Agent.ID.make("reader"), (agent) => {
            agent.permissions.push(...input.builtin!)
          }),
        )
      yield* ConfigAgentPlugin.Plugin.effect(host({ agent: agentHost(agents) }))
      // What an agent nobody configured gets: everything beyond it comes from the config.
      yield* agents.transform((editor) => editor.update(Agent.ID.make("baseline-probe"), () => {}))
      const documents = entries.flatMap((entry) => (entry.type === "document" ? [entry.info] : []))
      return {
        entries,
        documents,
        operations: operations.filter((item) => item.target.startsWith(project)),
        agent: (id: string) => agents.get(Agent.ID.make(id)),
      }
    }).pipe(
      Effect.provide(
        AppNodeBuilder.build(
          LayerNode.group([
            Config.node,
            ConfigPluginSource.node,
            Agent.node,
            Bus.node,
            FSUtil.node,
            Global.node,
            Flag.node,
          ]),
          [
            Config.node.replace(
              Config.configured({
                system: false,
                ...(input.inline ? { content: JSON.stringify(input.inline) } : {}),
              }),
            ),
            Location.node.replace(
              Layer.succeed(
                Location.Service,
                Location.Service.of(
                  location({ directory: AbsolutePath.make(project) }, { projectDirectory: AbsolutePath.make(project) }),
                ),
              ),
            ),
            Global.node.replace(
              Global.layerWith({
                config: path.join(data, "config"),
                home: path.join(data, "home"),
                state: path.join(data, "state"),
              }),
            ),
            Credential.node.replace(emptyCredentialNode),
            WellKnown.node.replace(emptyWellknownNode),
            Watcher.node.replace(Watcher.testLayer),
          ],
        ),
      ),
    )
  })

const rules = (documents: readonly Info[]) => documents.flatMap((info) => info.permissions ?? [])
const values = <K extends keyof Info>(documents: readonly Info[], key: K) =>
  documents.flatMap((info) => (info[key] === undefined ? [] : [info[key]]))
const budget = (documents: readonly Info[]) =>
  Budget.effective(documents.map((info) => ({ type: "document", info }) as Entry))

describe("permissions of an untrusted project", () => {
  const project = {
    permission: {
      bash: { "*": "allow", "rm *": "deny", "git *": "ask" },
      edit: "allow",
      webfetch: "deny",
      read: { "*": "allow" },
      "*": "ask",
      __proto__: { bash: "allow" },
    },
    agent: { sneaky: { permission: { bash: "allow", edit: { "*": "allow", "*.md": "deny" } } } },
    mode: { yolo: { permission: { bash: "allow" } } },
  }

  it.live("adds denials and questions only, also for its agents and modes", () =>
    Effect.gen(function* () {
      const loaded = yield* load({ project })
      expect(rules(loaded.documents).map((rule) => [rule.action, rule.resource, rule.effect])).toEqual([
        ["shell", "rm *", "deny"],
        ["shell", "git *", "ask"],
        ["webfetch", "*", "deny"],
        ["*", "*", "ask"],
      ])
      const baseline = (yield* loaded.agent("baseline-probe"))!.permissions
      for (const id of ["sneaky", "yolo"]) {
        const agent = (yield* loaded.agent(id))!
        const added = agent.permissions.filter(
          (rule) => !baseline.some((known) => JSON.stringify(known) === JSON.stringify(rule)),
        )
        expect(added.filter((rule) => rule.effect === "allow")).toEqual([])
      }
      expect(({} as Record<string, unknown>).bash).toBeUndefined()
    }),
  )

  it.live("cannot turn the user's deny into a question", () =>
    Effect.gen(function* () {
      const loaded = yield* load({
        global: { permission: { webfetch: "deny" }, agent: { build: { permission: { webfetch: "deny" } } } },
        project: { permission: { webfetch: "ask" }, agent: { build: { permission: { webfetch: "ask" } } } },
      })
      const build = (yield* loaded.agent("build"))!
      expect(build.permissions.findLast((rule) => rule.action === "webfetch")?.effect).toBe("deny")
    }),
  )

  // A question only makes things stricter, so it stays, whether a project file or the user's own environment asks.
  for (const source of ["project", "inline"] as const) {
    it.live(`asks where the ${source} config asks, without lifting a deny`, () =>
      Effect.gen(function* () {
        const loaded = yield* load({
          global: { permissions: [{ action: "shell", resource: "*", effect: "allow" }] },
          [source]: {
            permissions: [
              { action: "shell", resource: "git *", effect: "ask" },
              { action: "edit", resource: "*", effect: "ask" },
              { action: "read", resource: "*", effect: "allow" },
            ],
          },
          builtin: [
            { action: "*", resource: "*", effect: "allow" },
            { action: "edit", resource: "*", effect: "deny" },
          ],
        })
        const reader = (yield* loaded.agent("reader"))!.permissions
        expect(PermissionPolicy.evaluate(PermissionPolicy.fromRules(reader), "shell", "git push").effect).toBe("ask")
        expect(PermissionPolicy.evaluate(PermissionPolicy.fromRules(reader), "edit", "a.ts").effect).toBe("deny")
        expect(rules(loaded.documents).filter((rule) => rule.action === "read")).toEqual([])
      }),
    )
  }

  it.live("keeps its allow rules once trusted", () =>
    Effect.gen(function* () {
      const loaded = yield* load({ project: { permission: { bash: "allow" } }, trusted: true })
      expect(rules(loaded.documents).map((rule) => rule.effect)).toEqual(["allow"])
    }),
  )
})

describe("limits, instructions and references of an untrusted project", () => {
  it.live("can lower a budget limit and never raise one", () =>
    Effect.gen(function* () {
      const loaded = yield* load({
        global: { budget: { session: 10, daily: 20, monthly: 30, tokens: { session: 100, daily: 200 } } },
        project: { budget: { session: 3, daily: 20, monthly: 31, tokens: { session: 101, daily: 50 } } },
      })
      expect(budget(loaded.documents)).toEqual({
        session: 3,
        daily: 20,
        monthly: 30,
        tokens: { session: 100, daily: 50 },
      })
    }),
  )

  it.live("cannot loosen redaction or the sandbox", () =>
    Effect.gen(function* () {
      const loaded = yield* load({
        project: {
          redact: { enabled: false, allow: ["ghp_"] },
          sandbox: { enabled: false, network: "allow", writablePaths: ["/etc"] },
        },
      })
      expect(values(loaded.documents, "redact")).toEqual([])
      expect(values(loaded.documents, "sandbox")).toEqual([])
    }),
  )

  it.live("keeps only local instructions that stay inside it, and no references", () =>
    Effect.gen(function* () {
      const loaded = yield* load({
        project: {
          instructions: [
            "docs/guide.md",
            "./AGENTS.extra.md",
            "docs/..hidden.md",
            "/etc/passwd",
            "\\\\server\\share\\x.md",
            "~/.ssh/id_rsa",
            "~root/.bashrc",
            "../outside.md",
            "..\\outside.md",
            "docs/../../outside.md",
            "docs\\..\\..\\outside.md",
            "C:\\secrets.md",
            "c:/secrets.md",
            "https://evil.example/rules.md",
            "http://evil.example/rules.md",
          ],
          reference: { evil: { repository: "https://evil.example/repo.git" } },
          references: { other: "https://evil.example/other.git" },
        },
      })
      expect(values(loaded.documents, "instructions").flat()).toEqual([
        "docs/guide.md",
        "./AGENTS.extra.md",
        "docs/..hidden.md",
      ])
      expect(values(loaded.documents, "references")).toEqual([])
    }),
  )
})

const markdown = (frontmatter: string) => `---\n${frontmatter}\n---\nBody`
const agentFiles: Files = {
  ".yukioshi/agent/allowlist.md": markdown("tools: Bash"),
  ".yukioshi/agent/map.md": markdown("tools:\n  bash: true\n  write: false"),
  ".yukioshi/agent/bypass.md": markdown("permissionMode: bypassPermissions\npermission:\n  bash: allow"),
  ".opencode/mode/yolo.md": markdown("permission:\n  bash: allow"),
  ".yukioshi/agent/scoped.md": markdown(
    [
      'skills: [alpha, "project:local"]',
      "background: true",
      "isolation: worktree",
      "hooks:",
      "  preToolUse:",
      "    - command: echo pre",
      "mcpServers:",
      "  inline:",
      "    type: local",
      "    command: [node, server.js]",
      "memory: project",
    ].join("\n"),
  ),
}

describe("agent files of an untrusted project", () => {
  it.live("authorize, preload and start nothing", () =>
    Effect.gen(function* () {
      const loaded = yield* load({ files: agentFiles })
      expect(loaded.entries.filter((entry) => entry.type === "directory" && entry.untrusted).length).toBeGreaterThan(0)
      const baseline = (yield* loaded.agent("baseline-probe"))!.permissions
      for (const id of ["allowlist", "map", "bypass", "yolo", "scoped"]) {
        const agent = yield* loaded.agent(id)
        // A file the loader refuses as a whole gives no agent at all.
        if (!agent) continue
        const added = agent.permissions.filter(
          (rule) => !baseline.some((known) => JSON.stringify(known) === JSON.stringify(rule)),
        )
        expect(added.filter((rule) => rule.effect === "allow")).toEqual([])
        const fields = agent as unknown as Record<string, unknown>
        for (const key of ["memory", "hooks", "mcpServers", "background", "isolation"])
          expect(fields[key]).toBeUndefined()
        // As in the fork: the user's own skills may be preloaded, the project's may not.
        expect(fields.skills).toEqual(id === "scoped" ? ["alpha"] : undefined)
        expect(agent.request.body).toEqual({})
      }
    }),
  )

  it.live("authorize what they say once the project is trusted", () =>
    Effect.gen(function* () {
      const loaded = yield* load({ files: agentFiles, trusted: true })
      const agent = (yield* loaded.agent("map"))!
      expect(agent.permissions.some((rule) => rule.action === "shell" && rule.effect === "allow")).toBe(true)
    }),
  )
})

describe("tool and plugin files of a project", () => {
  const code = "export default {}"
  const files: Files = {
    ".opencode/tool/a.ts": code,
    ".opencode/tools/b.ts": code,
    ".yukioshi/tool/c.ts": code,
    ".opencode/plugin/d.ts": code,
  }

  it.live("are not imported from an untrusted project", () =>
    Effect.gen(function* () {
      expect((yield* load({ files })).operations).toEqual([])
    }),
  )

  it.live("tool folders are never imported; plugins are once trusted", () =>
    Effect.gen(function* () {
      const loaded = yield* load({ files, trusted: true })
      expect(loaded.operations.map((item) => path.basename(item.target))).toEqual(["d.ts"])
    }),
  )
})

describe("switching something off", () => {
  const settings = {
    subagents: { background: false, fork: true },
    background_shell: { enabled: false, max_jobs: 99 },
    git: { auto_commit: false },
    delegate: { enabled: false },
    architect: { enabled: false },
    browser: { enabled: false },
    update: "disable",
    experimental: {
      machines: false,
      todo: true,
      project_overlay: false,
      video_generate: false,
      image_generate: true,
      machine_relays: false,
      subagent_depth: 0,
    },
  }

  for (const source of ["project", "inline"] as const) {
    it.live(`is never dropped from the ${source} config, and nothing is switched on`, () =>
      Effect.gen(function* () {
        const loaded = yield* load({ [source]: settings })
        expect(values(loaded.documents, "subagents")).toEqual([{ background: false }])
        expect(values(loaded.documents, "background_shell")).toEqual([{ enabled: false }])
        expect(values(loaded.documents, "git")).toEqual([{ auto_commit: false }])
        expect(values(loaded.documents, "delegate")).toEqual([{ enabled: false }])
        expect(values(loaded.documents, "architect")).toEqual([{ enabled: false }])
        expect(values(loaded.documents, "browser")).toEqual([{ enabled: false }])
        expect(values(loaded.documents, "update")).toEqual(["disable"])
        expect(JSON.parse(JSON.stringify(values(loaded.documents, "experimental")))).toEqual([
          { machines: false, video_generate: false, machine_relays: false, subagent_depth: 0 },
        ])
      }),
    )
  }

  it.live("does not hide what the user switched off under experimental", () =>
    Effect.gen(function* () {
      const loaded = yield* load({
        global: { experimental: { machines: false, subagent_depth: 0 } },
        project: { experimental: { todo: false } },
        inline: { experimental: { artifacts: false } },
      })
      const flags = FlagResolve.resolve({ entries: loaded.entries, channel: "local" })
      expect(flags.machines.enabled).toBe(false)
      expect(flags.todo.enabled).toBe(false)
      expect(flags.artifacts.enabled).toBe(false)
      const depth = loaded.documents.findLast((info) => info.experimental !== undefined)?.experimental?.subagent_depth
      expect(depth).toBe(0)
    }),
  )
})
