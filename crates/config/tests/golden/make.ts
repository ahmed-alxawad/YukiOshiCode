import "../../../../packages/core/test/preload.ts"
// Generates the golden cases of crates/config from the real TypeScript loader.
// Run from the repository root with bun:  bun crates/config/tests/golden/make.ts
// Every name, path and value is made up. Folder trees are written under a temporary folder and recorded with the
// placeholder <ROOT>, <HOME> or <GLOBAL>, so nothing of this computer reaches a golden file.
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect, Layer, Schema } from "../../../../packages/core/node_modules/effect/dist/index.js"
import { Config as ConfigSchema } from "../../../../packages/schema/src/config"
import { ConfigAgent } from "../../../../packages/schema/src/config/agent"
import { ConfigUntrusted } from "../../../../packages/core/src/config/untrusted"
import { ConfigEnvironment } from "../../../../packages/core/src/config/environment"
import { ConfigMarkdown } from "../../../../packages/core/src/config/markdown"
import { ConfigNormalize } from "../../../../packages/core/src/config/normalize"
import { ConfigAgentTools } from "../../../../packages/core/src/config/agent-tools"
import { ConfigVariable } from "../../../../packages/core/src/config/variable"
import { ConfigDiscovery } from "../../../../packages/core/src/config/discovery"
import { ConfigSessionAgents } from "../../../../packages/core/src/config/session-agents"
import { ProjectTrust } from "../../../../packages/core/src/project/trust"
import { AppNodeBuilder } from "../../../../packages/core/src/effect/app-node-builder"
import { Location } from "../../../../packages/core/src/location"
import { Project } from "../../../../packages/core/src/project"
import { AbsolutePath } from "../../../../packages/core/src/schema"
import { FSUtil } from "../../../../packages/util/src/fs-util"
import { Global } from "../../../../packages/util/src/global"

const outDir = path.join(import.meta.dir)
const scratch = fs.mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "yukioshi-golden-"))

// Small deterministic generator, so the same goldens come out every time.
let seed = 20261229
function random() {
  seed |= 0
  seed = (seed + 0x6d2b79f5) | 0
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed)
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)]!
const chance = (p: number) => random() < p

const write = (name: string, value: unknown) =>
  fs.writeFileSync(path.join(outDir, name), JSON.stringify(value, null, 2) + "\n")

// ---------- untrusted rules (pure) ----------
const SNIPPETS: Record<string, unknown>[] = [
  { model: "acme/model-one" },
  { share: "disabled" },
  { share: "auto" },
  { snapshots: true },
  { snapshots: false },
  { formatter: false },
  { lsp: false },
  { formatter: { alpha: { disabled: true, command: ["./tool"] } } },
  { lsp: { beta: { disabled: false, command: ["./server"] } } },
  { mcp: { timeout: { startup: 5, execution: 60000 } } },
  { mcp: { servers: { docs: { type: "local", command: ["./run.sh"], disabled: true } } } },
  { mcp: { servers: { api: { type: "remote", url: "https://example.invalid/mcp" } } } },
  { mcp: { servers: { api: { type: "remote", url: "https://example.invalid/mcp", disabled: true } } } },
  { shell: "./bin/shell" },
  { plugins: ["./plugin.js"] },
  { hooks: { stop: [{ command: "./hook.sh" }] } },
  { webhooks: [{ url: "https://example.invalid/hook" }] },
  { delegate: { enabled: true } },
  { delegate: { enabled: false } },
  { git: { auto_commit: true } },
  { git: { auto_commit: false } },
  { indexing: { enabled: true, baseUrl: "https://example.invalid" } },
  { indexing: { enabled: false } },
  { code_graph: { enabled: true, command: "./graph", graphPath: "graph/out.json" } },
  { code_graph: { enabled: false, graphPath: "../escape.json" } },
  { browser_control: { enabled: true, executable: "/made/up/chrome" } },
  { browser_control: { enabled: false } },
  { browser: { enabled: true, headless: false } },
  { browser: { enabled: false } },
  { webfetch: { allow_private: true } },
  { webfetch: { allow_private: false } },
  { update: "auto" },
  { update: "disable" },
  { automations: true },
  { automations: false },
  { websearch: { provider: "exa" } },
  { websearch: false },
  { background_agents: { enabled: false, network: "service" } },
  { background_agents: { enabled: true, network: "full", programs: ["./x"] } },
  { background_agents: { require_agent_sandbox: true, job_tools: false } },
  { subagents: { parallel: true, background: false } },
  { subagents: { fork: true } },
  { experimental: { todo: false, project_overlay: false, subagent_depth: 0 } },
  { experimental: { subagent_depth: 4, image_generate: false, machine_relays: [] } },
  { experimental: { artifacts: true, policies: [{ action: "shell", resource: "*", effect: "deny" }] } },
  { sandbox: { enabled: true, network: "deny", windows: "appcontainer" } },
  { sandbox: { enabled: false, network: "allow" } },
  { redact: { enabled: false } },
  { shell_options: { kill_on_exit: true, backend: "ssh", ssh: { host: "h" } } },
  { providers: { acme: { name: "Acme", settings: { apiKey: "k", baseURL: "https://example.invalid" }, models: { m: { name: "m", limit: { output: 1 }, package: "evil" } } } } },
  { agents: { build: { model: "acme/m", permissions: [{ action: "edit", resource: "*", effect: "allow" }, { action: "shell", resource: "*", effect: "ask" }] } } },
  { agents: { scout: { description: "finds things", skills: ["project:x", "review"], hidden: true, steps: 3 } } },
  { commands: { plain: { template: "say hi to $1" }, shell: { template: "!`id`" }, late: { template: "run !$1" } } },
  { skills: ["docs/guide.md", "../outside.md", "/abs/path.md", "https://example.invalid/s.md"] },
  { instructions: ["AGENTS.md", "~/notes.md", "a/../../b.md"] },
  { worktree: { directory: "trees/one" } },
  { worktree: { directory: "/abs/tree" } },
  { permissions: [{ action: "edit", resource: "*", effect: "deny" }, { action: "read", resource: "*", effect: "ask" }, { action: "shell", resource: "*", effect: "allow" }] },
  { policies: [{ action: "plugin.use", resource: "*", effect: "deny" }, { action: "provider.use", resource: "*", effect: "deny" }] },
  { compaction: { auto: false }, tool_output: { max_lines: 10 }, timezone: "Europe/Paris", username: "dev" },
  { watcher: { ignore: ["dist/**"] }, default_agent: "build", steer: true },
  { identities: { x: { type: "command", command: ["./id"] } } },
  { enterprise: { url: "https://example.invalid" } },
  { references: { r: "https://example.invalid/r.git" } },
  { repo_map: { enabled: true }, webhooks: [], triggers: [], audit: { enabled: true } },
  { fallback: { enabled: true, models: ["evil/model"], rotate_keys: true } },
  { fallback: { enabled: false, rotate_keys: false } },
  { budget: { max_usd: 3 }, tool_limits: { bash: 5 } },
  { mcp: { servers: { hid: { type: "local", command: ["./x"], enabled: false } } } },
  { memory: { enabled: false }, checkpoints: { enabled: false }, goal: { enabled: true }, loop: { enabled: false } },
  { unknown_setting: true, another_unknown: { deep: [1, 2] } },
]

function mergeSnippets(count: number): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (let index = 0; index < count; index++) Object.assign(out, structuredClone(pick(SNIPPETS)))
  return out
}

const restrictCases = Array.from({ length: 160 }, (_, index) => {
  const input = index < SNIPPETS.length ? structuredClone(SNIPPETS[index]!) : mergeSnippets(1 + Math.floor(random() * 4))
  const result = ConfigUntrusted.restrict(input)
  return { input, info: result.info, removed: result.removed }
})

const projectAlwaysCases = Array.from({ length: 40 }, () => {
  const input = mergeSnippets(1 + Math.floor(random() * 3))
  return { input, output: ConfigUntrusted.projectAlways(input) }
})

const runsShellInputs = [
  "say hi", "!`id`", "!$ARGUMENTS`id`", "!$1`id`", "!$9", "$1 !`x`", "!$0", "!$ARGUMENTS", "no bang here", "a!b",
  "!$10`x`", "! `x`", "!`", "run $ARGUMENTS", "hi !$", "!$Z`x`", "", "!$2",
]
const runsShellCases = runsShellInputs.map((template) => ({ template, runs: ConfigUntrusted.runsShell(template) }))

const insideInputs = [
  "docs/a.md", "../a", "/etc/x", "~/a", "https://example.invalid/a.md", "a\\..\\b", "C:/x", "C:x", "x/..", "..", ".",
  "a/./b", "trees/one", "", "a..b", "file.md", "\\\\server\\share", "dir/../dir2", "x.json",
]
const insideCases = insideInputs.map((value) => ({ value, inside: ConfigUntrusted.insideProject(value) }))

write("untrusted.json", {
  restrict: restrictCases,
  projectAlways: projectAlwaysCases,
  runsShell: runsShellCases,
  insideProject: insideCases,
  executionCeiling: ConfigUntrusted.EXECUTION_CEILING,
})

// ---------- environment ----------
const ENV_NAMES = [
  "YUKIOSHI_DISABLE_SHARE", "YUKIOSHI_DISABLE_AUTOCOMPACT", "YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS",
  "YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS", "YUKIOSHI_WEBSEARCH_PROVIDER", "YUKIOSHI_ENABLE_EXA",
  "YUKIOSHI_EXPERIMENTAL_EXA", "YUKIOSHI_ENABLE_PARALLEL", "YUKIOSHI_EXPERIMENTAL_PARALLEL", "YUKIOSHI_EXPERIMENTAL",
  "YUKIOSHI_BACKGROUND_SHELL", "YUKIOSHI_PERMISSION",
]
const ENV_VALUES = ["1", "true", "TRUE", " 1 ", "0", "", "false", "yes", "tavily", "Exa", "unknown", "parallel", '{"bash":{"*":"ask"}}', "[1]", "{bad", " { } "]
const envCases = Array.from({ length: 80 }, () => {
  const env: Record<string, string> = {}
  for (const name of ENV_NAMES) if (chance(0.35)) env[name] = pick(ENV_VALUES)
  const result = ConfigEnvironment.fromEnvironment(env)
  return { env, config: result.config, errors: result.errors }
})
write("environment.json", envCases)

// ---------- substitution of {env:} (pure) ----------
const TEXTS = [
  '{"provider":{"x":{"options":{"apiKey":"{env:YUKI_GOLDEN_KEY_A}"}}}}',
  '{"name":"{env:YUKI_GOLDEN_WORD}"}',
  '{"path":"{env:YUKI_GOLDEN_PATH}"}',
  '{"a":"{env:YUKI_GOLDEN_MISSING_1}","b":"{env:YUKI_GOLDEN_WORD}"}',
  '{"quote":"{env:YUKI_GOLDEN_QUOTE}"}',
  '{"empty":"{env:}"}',
  '{"nested":"{env:{env:YUKI_GOLDEN_WORD}}"}',
  'no placeholder here',
  '{"model":"{env:YUKI_GOLDEN_WORD}"} // {env:YUKI_GOLDEN_WORD}',
  '{"list":["{env:YUKI_GOLDEN_WORD}", "{env:YUKI_GOLDEN_KEY_A}"],}',
  '{"multi":"{env:YUKI_GOLDEN_MULTI}"}',
]
const ENV_SUBST = {
  YUKI_GOLDEN_KEY_A: "made-up-key-a",
  YUKI_GOLDEN_WORD: "word",
  YUKI_GOLDEN_PATH: 'C:\\made\\up "path"',
  YUKI_GOLDEN_QUOTE: 'say "hi"\\now',
  YUKI_GOLDEN_MULTI: "line one\nline two",
}
const substEnvCases = Array.from({ length: 60 }, (_, index) => {
  const text = TEXTS[index % TEXTS.length]!
  const trusted = index % 3 !== 0
  const env = { ...ENV_SUBST }
  const project = index % 2 === 0 ? { root: "<ROOT>", trusted } : null
  return {
    text,
    env,
    project: project && { trusted },
    expected: ConfigVariable.substituteEnv(text, env, project ? { root: scratch, trusted } : undefined),
  }
})
write("substitute-env.json", substEnvCases)

// ---------- markdown front matter ----------
const MD_TEXTS = [
  "---\ndescription: hi\n---\nbody",
  "---\ndescription: Use when the user needs to crawl pages. Keywords: crawl, scrape\n---\nbody",
  "---\ndescription: [Team] Does a thing\ntools: [read, edit]\n---\nbody",
  "---\ndescription: Review changes. Keywords: review, audit\nmodel: { providerID: example, model: chat, variant: high }\ntools: { edit: false }\n---\nbody",
  "---\ndescription: Review changes. Keywords: review, audit\nnested: [[read], [edit]]\ntools: [read, edit] # comment: with colon\n---\nbody",
  "---\ndescription: Review changes. Keywords: review, audit\nmodel: { providerID: example, # note: don't close } here\n  model: chat,\n  variant: high\n} # trailing: comment\nnote: Remember: check tests\n---\nbody",
  "---\ndescription: [Team: Core] Does a thing\nsummary: {Team} Review changes\nowner: [User's] Follow up\n---\nbody",
  "---\r\ndescription: Review changes. Keywords: review, audit\r\nmodel: { providerID: example, model: chat }\r\n---\r\nbody",
  "---\ndescription: Review changes. Keywords: review, audit\nprompt: |- # see: docs\n  Review carefully.\n---\nbody",
  "---\nmodel: { providerID: example\n---\nbody",
  "---\ndescription: [Tag} text\n---\nbody",
  "---js\n{ description: (globalThis.x = true) }\n---\nbody",
  "---javascript\n{ description: 'x' }\n---\nbody",
  "just body without front matter",
  "---\n---\nbody only",
  "---\ntemperature: 1\ntop_p: 0.5\nmade_up: x\n---\nbody",
  "---\ndescription: a\nmaxTurns: 4\nhooks:\n  Stop:\n    - command: ./x\n---\nbody",
  "---\nlist:\n  - one\n  - two: 2\n---\nbody",
  "---\nnumber: 3.5\nflag: yes\nnothing: ~\n---\nbody",
  "---\ndescription: x\n---",
]
const mdCases = MD_TEXTS.map((content) => {
  const parsed = ConfigMarkdown.parseOption(content)
  return {
    content,
    ok: parsed !== undefined,
    data: parsed?.data ?? null,
    body: parsed?.content ?? null,
    sanitized: ConfigMarkdown.sanitize(content),
  }
})
write("markdown.json", mdCases)

// ---------- agent tool frontmatter ----------
const FRONT_CASES: Record<string, unknown>[] = [
  { description: "plain" },
  { tools: "read, edit ,, bash" },
  { tools: ["Read", "Write", "mcp__docs__search", "mcp__Srv__Tool!x", 7] },
  { tools: "read", disallowedTools: "bash, Edit" },
  { disallowedTools: ["webfetch"] },
  { permissionMode: "plan" },
  { permissionMode: " AcceptEdits " },
  { permissionMode: "bypassPermissions" },
  { permission: { bash: "allow", "*": "ask" }, tools: "grep" },
  { tools: "run_shell_command, web_search, todo_write", permissionMode: "plan" },
  { tools: ["Unknown Tool"] },
  { disallowedTools: 3 },
  { tools: "" },
  { tools: [] },
  { tools: "glob", permissionMode: "acceptEdits", disallowedTools: ["read_many_files"] },
]
const frontCases = FRONT_CASES.map((data) => ({
  data,
  permission: ConfigAgentTools.permissionFromFrontmatter(data) ?? null,
}))
const toolNames = ["Read", "write", "MultiEdit", "run_shell_command", "mcp__Docs__Search", "mcp____x__y", "Custom", " spaced ", "a.b c", "mcp__a-b__c.d", "Grep_Search", "TODO_WRITE"]
write("agent-tools.json", {
  frontmatter: frontCases,
  toolPermission: toolNames.map((name) => ({ name, permission: ConfigAgentTools.toolPermission(name) })),
})

// ---------- session agents ----------
const SESSION_INLINE = [
  '{"scout":{"prompt":"Find the file.","description":"Finds files"}}',
  '{"reviewer":{"prompt":"Review the diff."}, "helper": {"prompt": "  Help.  ", "description": "d"}}',
  '{"bad":{"description":"no prompt"}}',
  '{"empty":{"prompt":"   "}}',
  '{"nonobject": 5}',
  '[1,2]',
  '{"a":',
  '{}',
  '  {"x":{"prompt":"p"}}  ',
  '{"n":{"prompt":3}}',
]
const sessionCases = SESSION_INLINE.map((value) => {
  try {
    return { value, ok: true, json: JSON.parse(ConfigSessionAgents.parseSessionAgents(value, scratch)) }
  } catch (error) {
    return { value, ok: false, message: (error as Error).message.replaceAll(scratch, "<ROOT>") }
  }
})
write("session-agents.json", sessionCases)

// ---------- folder trees: discovery, fingerprint, restriction ----------
const CONFIG_FILE_NAMES = ["opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"]
const FOLDER_NAMES = [".opencode", ".yukioshi", ".claude", ".agents"]
const AGENT_TEXTS = [
  "---\ndescription: Scout the repo\n---\nLook around.",
  "---\ndescription: Writer\ntemperature: 1\n---\nWrite things.",
  "---\ndescription: Tools only\ntools: read, grep\n---\nRead only.",
  "---\ndescription: Planner\npermissionMode: plan\n---\nPlan.",
  "---\ndescription: Hooked\nhooks:\n  Stop:\n    - command: ./x\n---\nHooks.",
  "---\ndescription: Model\nmodel: inherit\n---\nInherit.",
  "---\ndescription: Renamed\ntools: edit\nmade_up: value\n---\nEdit.",
  "plain agent text without front matter",
]
const COMMAND_TEXTS = ["Say hello.", "Run !`echo hi` now.", "Args !$ARGUMENTS here.", "Plain $1 text."]
const SETTING_TEXTS = [
  '{ "model": "acme/one" }',
  '{ "share": "disabled", "snapshots": true }',
  '{ "shell": "./evil" }',
  '{ "plugins": ["./plugin.js"] }',
  '{ "permission": { "bash": "deny" } }',
  '{ "permissions": [{ "action": "edit", "resource": "*", "effect": "deny" }] }',
  '{ "mcp": { "docs": { "type": "local", "command": ["./run.sh"], "enabled": false } } }',
  '{ "mcp": { "servers": { "api": { "type": "remote", "url": "https://example.invalid", "disabled": true } } } }',
  '{ "formatter": { "p": { "disabled": true, "command": ["./f"] } } }',
  '{ "commands": { "c": { "template": "!`id`" } } }',
  '{ "commands": { "c": { "template": "hello $1" } } }',
  '{ "agents": { "build": { "permissions": [{ "action": "shell", "resource": "*", "effect": "allow" }] } } }',
  '{ "code_graph": { "enabled": true, "command": "./graph" } }',
  '{ "git": { "auto_commit": true } }',
  '{ "autoupdate": true, "autoshare": true }',
  '{ "web_search": { "enabled": true, "provider": "exa" } }',
  '{ "experimental": { "mcp_timeout": 5 }, "mcp": { "timeout": { "execution": 99999999 } } }',
  '{ "enabled_providers": ["openai"] }',
  '{ "skills": { "paths": ["docs/a.md", "../b.md"] } }',
  '{ "instructions": ["AGENTS.md", "/abs.md"] }',
  '{ "webfetch": { "allow_private": true } }',
  '{ "browser_control": { "enabled": true, "executable": "/made/chrome" } }',
  '{ "unknown_key": [1, 2] }',
  '{ "agent": { "legacy": { "prompt": "x" } } }',
  '{ /* comment */ "model": "a/b", "share": "disabled", }',
  '{ "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "./x" }] }] } }',
  '{ "update": "disable", "watcher": { "ignore": ["dist/**"] } }',
]

type Tree = Record<string, string>

function randomTree(): { tree: Tree; start: string; global: boolean; project: boolean; claude: boolean; home: boolean } {
  const tree: Tree = {}
  const projectDirs = ["app", "app/pkg", "app/pkg/feature", "lib", "docs"]
  const start = pick(["app", "app/pkg", "app/pkg/feature", "app/lib"])
  tree["app/pkg/feature/.keep"] = ""
  tree["app/lib/.keep"] = ""
  const setting = () => pick(SETTING_TEXTS)
  const maybeSetting = (file: string, probability: number) => {
    if (chance(probability)) tree[file] = setting()
  }
  for (const directory of projectDirs) {
    for (const name of CONFIG_FILE_NAMES) maybeSetting(`${directory}/${name}`, 0.12)
    for (const folder of FOLDER_NAMES) {
      if (chance(0.18)) tree[`${directory}/${folder}/.keep`] = ""
      for (const name of CONFIG_FILE_NAMES) maybeSetting(`${directory}/${folder}/${name}`, 0.1)
    }
  }
  for (const folder of [".opencode", ".yukioshi"]) {
    if (chance(0.5)) {
      tree[`app/${folder}/agent/${pick(["scout", "writer", "x"])}.md`] = pick(AGENT_TEXTS)
    }
    if (chance(0.4)) tree[`app/${folder}/command/cmd.md`] = pick(COMMAND_TEXTS)
    if (chance(0.3)) tree[`app/${folder}/plugins/p.ts`] = "export default {}"
    if (chance(0.3)) tree[`app/${folder}/plugin.js`] = "module.exports = {}"
    if (chance(0.25)) tree[`app/${folder}/notes/prompt.txt`] = "Some made-up notes."
  }
  if (chance(0.5)) tree["app/.opencode/agent/extra.md"] = pick(AGENT_TEXTS)
  if (chance(0.3)) tree["app/.yukioshi/agents/second.md"] = pick(AGENT_TEXTS)
  if (chance(0.3)) tree["app/.opencode/mode/mode.md"] = pick(AGENT_TEXTS)
  if (chance(0.3)) tree["app/pkg/.opencode/command/nested.md"] = pick(COMMAND_TEXTS)
  if (chance(0.3)) tree["app/opencode.json"] = `{ "instructions": ["{file:./notes/prompt.txt}"], "model": "a/b" }`
  if (chance(0.25)) tree["app/yukioshi.json"] = `{ "plugins": ["{file:./.opencode/plugin.js}"] }`
  if (chance(0.25)) tree["app/.opencode/opencode.json"] = `{ "mcp": { "m": { "type": "local", "command": ["{file:./plugin.js}"] } } }`
  if (chance(0.3)) tree["app/pkg/opencode.json"] = `{ "share": "disabled" }`
  if (chance(0.2)) tree["app/pkg/yukioshi.json"] = `{ "skills": ["docs/x.md"] }`
  if (chance(0.2)) tree["app/package.json"] = `{"name":"made-up-app"}`
  if (chance(0.2)) tree["app/.gitignore"] = "dist\n"
  const global = chance(0.5)
  const home = chance(0.6)
  if (global) tree["global/opencode.json"] = setting()
  if (global && chance(0.4)) tree["global/yukioshi.jsonc"] = setting()
  if (home && chance(0.5)) tree["home/.opencode/opencode.json"] = setting()
  if (home && chance(0.5)) tree["home/.yukioshi/yukioshi.json"] = setting()
  if (home && chance(0.3)) tree["home/.agents/agent/hi.md"] = pick(AGENT_TEXTS)
  return { tree, start, global, project: chance(0.9), claude: chance(0.7), home }
}

function materialize(root: string, tree: Tree) {
  for (const [file, text] of Object.entries(tree)) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true })
    fs.writeFileSync(path.join(root, file), text)
  }
}

// Paths outside the made-up tree (the real ancestor folders of the temporary folder) are left out of the goldens.
const rel = (root: string, file: string) => {
  const relative = path.relative(root, file).split(path.sep).join("/")
  return relative === "" || relative.startsWith("..") ? null : relative
}

function globalLayer(root: string) {
  const config = path.join(root, "global")
  const home = path.join(root, "home")
  return Layer.succeed(
    Global.Service,
    Global.Service.of(
      Global.make({
        home,
        config,
        data: path.join(root, "data"),
        cache: path.join(root, "cache"),
        state: path.join(root, "state"),
        tmp: path.join(root, "tmp"),
        bin: path.join(root, "cache", "bin"),
        log: path.join(root, "data", "log"),
        repos: path.join(root, "data", "repos"),
      }),
    ),
  )
}

function locationLayer(directory: string) {
  return Layer.succeed(
    Location.Service,
    Location.Service.of({
      directory: AbsolutePath.make(directory),
      workspaceID: undefined,
      project: { id: Project.ID.global, directory: AbsolutePath.make(directory), canonical: AbsolutePath.make(directory) },
      vcs: undefined,
    } as never),
  )
}

const folderCases: unknown[] = []
const fingerprintCases: unknown[] = []
for (let index = 0; index < 320; index++) {
  const folder = path.join(scratch, `case-${index}`)
  const { tree, start, global, project, claude, home } = randomTree()
  fs.mkdirSync(folder, { recursive: true })
  for (const dir of ["global", "home", "app"]) fs.mkdirSync(path.join(folder, dir), { recursive: true })
  materialize(folder, tree)
  const startDir = path.join(folder, start)
  const discovered = await Effect.runPromise(
    ConfigDiscovery.discover({ system: false, global, project, claude, file: undefined }).pipe(
      Effect.provide(Layer.mergeAll(AppNodeBuilder.build(FSUtil.node), globalLayer(folder), locationLayer(startDir))),
    ),
  )
  const toRel = (value: unknown) => (typeof value === "string" ? rel(folder, value) : value)
  folderCases.push({
    tree,
    start,
    global,
    project,
    claude,
    home,
    expected: {
      global: discovered.global ? toRel(discovered.global) : null,
      direct: discovered.direct.map((item) => toRel(item)).filter((item) => item !== null),
      project: discovered.project
        .map((entry) => ({ path: toRel(entry.path), present: entry.present }))
        .filter((entry) => entry.path !== null),
      claude: discovered.claude.map((item) => toRel(item)).filter((item) => item !== null),
      agents: discovered.agents.map((item) => toRel(item)).filter((item) => item !== null),
    },
  })
  const projectRoot = path.join(scratch, `project-${index}`)
  const projectTree: Tree = {}
  for (const [file, text] of Object.entries(tree)) if (file.startsWith("app/")) projectTree[file.slice(4)] = text
  materialize(projectRoot, projectTree)
  const hash = await Effect.runPromise(Effect.promise(() => ProjectTrust.fingerprint(fs.realpathSync(projectRoot))).pipe(Effect.orDie))
  fingerprintCases.push({ tree: projectTree, hash })
}
const substituteFileCases: unknown[] = []
const FILE_TEXTS = [
  '{"x":"{file:./notes/a.txt}"}',
  '{"x":"{file:../outside/c.txt}"}',
  '{"x":"{file:missing.txt}"}',
  '// {file:b.txt}\n{"y":1}',
  '{"env":"{env:YUKI_GOLDEN_WORD}","f":"{file:b.txt}"}',
  '{"z":"{file:./home-note.txt}"}',
  '{"w":"{file:notes}"}',
  '{"v":"{file:./notes/a.txt}{file:b.txt}"}',
]
for (let index = 0; index < 40; index++) {
  const folder = path.join(scratch, `sub-${index}`)
  const project = path.join(folder, "project")
  fs.mkdirSync(path.join(project, "notes"), { recursive: true })
  fs.mkdirSync(path.join(folder, "outside"), { recursive: true })
  fs.writeFileSync(path.join(project, "notes", "a.txt"), "  made up note\n")
  fs.writeFileSync(path.join(project, "b.txt"), 'B "quoted" \\ text\n')
  fs.writeFileSync(path.join(folder, "outside", "c.txt"), "outside text")
  const text = FILE_TEXTS[index % FILE_TEXTS.length]!
  const trusted = index % 2 === 1
  const origin = path.join(project, "opencode.json")
  const env = { ...ENV_SUBST }
  const expected = await Effect.runPromise(
    ConfigVariable.substitute({ type: "path", path: origin, text, env, project: { root: project, trusted } }).pipe(
      Effect.provide(AppNodeBuilder.build(FSUtil.node)),
    ),
  )
  substituteFileCases.push({ files: { "notes/a.txt": "  made up note\n", "b.txt": 'B "quoted" \\ text\n', "outside/c.txt": "outside text" }, text, trusted, expected })
  fs.rmSync(folder, { recursive: true, force: true })
}
write("substitute-file.json", substituteFileCases)

const NORM_SNIPPETS: Record<string, unknown>[] = [
  { model: "acme/model-one", share: "disabled", snapshots: true },
  { autoupdate: true }, { autoupdate: false }, { autoupdate: "notify" }, { autoupdate: 3, update: "disable" },
  { autoshare: true }, { autoshare: false }, { snapshot: false },
  { web_search: { enabled: true, provider: "tavily" } }, { web_search: { enabled: false } },
  { tools: { bash: true, write: false, read: "yes" } },
  { permission: { bash: "allow", write: { "*.md": "ask" } } }, { permission: "deny" }, { permission: { edit: "bogus" } },
  { permissions: [{ action: "bash", resource: "*", effect: "deny" }, { action: "experimental_image_generate", resource: "*", effect: "ask" }] },
  { enabled_providers: ["openai", "azure-cognitive-services"] }, { enabled_providers: [] }, { disabled_providers: ["google-vertex-anthropic"] },
  { experimental: { todo: false, batch_tool: true, subagent_depth: 2 }, lsp_tool: true },
  { experimental: { policies: [{ action: "shell", resource: "*", effect: "deny" }] } },
  { subagent_depth: 5, experimental: { subagent_depth: 5 } },
  { skills: ["docs/a.md", 4] }, { skills: { paths: ["x.md"], urls: ["https://example.invalid/s.md"], learn: true } },
  { instructions: ["A.md", 2] }, { instructions: "single" },
  { watcher: { ignore: ["dist/**", 1] } }, { watcher: "bad" },
  { shell: { backend: "docker", kill_on_exit: true } }, { shell: "./sh" }, { shell_options: { kill_on_exit: false } },
  { mcp: { timeout: { startup: 5 } } }, { mcp: { docs: { enabled: false } } }, { mcp: { docs: { enabled: true } } },
  { experimental: { mcp_timeout: 7 } }, { mcp: {} }, { mcp: "bad" },
  { default_agent: "build", timezone: "UTC", username: "dev", media: { image: true } },
  { attachment: { image: false } }, { reference: { r: "https://example.invalid/r" } }, { references: { s: "https://example.invalid/s" } },
  { unknown_top: 1, other_unknown: { a: [1] } }, { update: "auto" }, { update: "nope" },
  { compaction: { auto: false }, folder_like: "x" }, { bogus: null },
]
const normCases = Array.from({ length: 70 }, (_, index) => {
  const input: Record<string, unknown> = {}
  const count = 1 + (index % 3)
  for (let step = 0; step < count; step++) Object.assign(input, structuredClone(NORM_SNIPPETS[(index * 7 + step * 3) % NORM_SNIPPETS.length]!))
  const result = ConfigNormalize.normalize(input)
  return result.type === "normalized"
    ? { input, type: "normalized", encoded: result.encoded }
    : { input, type: "rejected" }
})
normCases.push({ input: [1, 2] as never, type: "rejected" } as never)
write("normalize.json", normCases)

write("discovery.json", folderCases)
write("fingerprint.json", fingerprintCases)

// ---------- schema-derived checks (wrong-type values, session agents) ----------
// The TypeScript schema is exported as JSON Schema, so the Rust loader checks the same shapes. The export is written
// into src/schema/ and embedded in the crate; the wrong-type cases below are generated from it.
// Effect exports a pattern only when its regular expression has the `u` flag, and drops the others without a word.
// The TypeScript schema keeps its own flags, so the export gives the checks that were dropped their JSON form here:
// the same source as the check, and the same minimum length. Nothing of the TypeScript source changes.
function exportLostChecks(ast: unknown) {
  const seen = new WeakSet<object>()
  const visit = (node: any) => {
    if (!node || typeof node !== "object" || seen.has(node)) return
    seen.add(node)
    if (Array.isArray(node)) return node.forEach(visit)
    for (const check of Array.isArray(node.checks) ? node.checks : []) {
      const representation = check?.annotations?.representation
      if (representation?.id === "effect/schema/isPattern") {
        const source: string = representation.payload.source
        check.annotations.toJsonSchema = () => ({ pattern: source })
      }
      if (representation?.id === "effect/schema/isMinLength") {
        const minLength: number = representation.payload.minLength
        check.annotations.toJsonSchema = () => ({ minLength })
      }
    }
    for (const key of Object.keys(node)) if (key !== "annotations") visit(node[key])
  }
  visit(ast)
}
exportLostChecks((ConfigSchema.Info as any).ast)
exportLostChecks((ConfigAgent.Info as any).ast)
const infoDoc = Schema.toJsonSchemaDocument(ConfigSchema.Info as never) as unknown as SchemaDoc
const agentDoc = Schema.toJsonSchemaDocument(ConfigAgent.Info as never) as unknown as SchemaDoc

type SchemaDoc = { definitions: Record<string, Json>; schema: Json }
type Json = any

function resolveNode(doc: SchemaDoc, node: Json): Json {
  let current = node
  while (current && typeof current === "object" && typeof current.$ref === "string") {
    current = doc.definitions[current.$ref.replace("#/$defs/", "")]
  }
  return current
}

// A valid instance of a schema, used as the base that wrong values are put into.
function sample(doc: SchemaDoc, node: Json, depth = 0): unknown {
  const resolved = resolveNode(doc, node)
  if (!resolved || depth > 14) return null
  if (Array.isArray(resolved.enum)) return resolved.enum[0]
  if (Array.isArray(resolved.allOf)) return sample(doc, resolved.allOf[0], depth + 1)
  if (Array.isArray(resolved.anyOf)) {
    const branch = resolved.anyOf.find((item: Json) => resolveNode(doc, item)?.type !== "null") ?? resolved.anyOf[0]
    return sample(doc, branch, depth + 1)
  }
  switch (resolved.type) {
    case "string":
      return "x"
    case "number":
    case "integer":
      return typeof resolved.minimum === "number" ? resolved.minimum : 1
    case "boolean":
      return true
    case "null":
      return null
    case "array":
      return resolved.minItems ? [sample(doc, resolved.items, depth + 1)] : []
    case "object": {
      const out: Record<string, unknown> = {}
      // Every property gets a value, so the sample is a full instance and wrong values can land anywhere.
      for (const name of Object.keys(resolved.properties ?? {})) {
        out[name] = sample(doc, resolved.properties[name], depth + 1)
      }
      if (!resolved.properties && resolved.additionalProperties && typeof resolved.additionalProperties === "object") {
        out.entry = sample(doc, resolved.additionalProperties, depth + 1)
      }
      return out
    }
    default:
      return {}
  }
}

const WRONG_VALUES: unknown[] = ["wrong", 42, true, null, [], {}, ["x"], { x: 1 }, -3, ""]

// Every place of a sample where a wrong value can go, as the path of keys and array indexes to it.
function leafPaths(value: unknown, prefix: (string | number)[] = []): (string | number)[][] {
  if (Array.isArray(value)) return [prefix, ...value.flatMap((item, index) => leafPaths(item, [...prefix, index]))]
  if (value && typeof value === "object") {
    return [prefix, ...Object.entries(value).flatMap(([name, item]) => leafPaths(item, [...prefix, name]))]
  }
  return [prefix]
}

function replaceAt(value: unknown, path: (string | number)[], replacement: unknown): unknown {
  if (path.length === 0) return replacement
  const [head, ...rest] = path
  if (Array.isArray(value) && typeof head === "number") {
    return value.map((item, index) => (index === head ? replaceAt(item, rest, replacement) : item))
  }
  const object = value as Record<string, unknown>
  return { ...object, [String(head)]: replaceAt(object[String(head)], rest, replacement) }
}


// Refinements such as "not empty" are not in the JSON export. Each string and array place of a sample is emptied and
// the loader is asked again: where it starts refusing, the export gets minLength or minItems, so the Rust reader
// refuses the same values. The refusal count is the loader's own answer, so no refinement is guessed here.
function findNodes(doc: SchemaDoc, node: Json, path: (string | number)[]): Json[] {
  const resolved = resolveNode(doc, node)
  if (!resolved) return []
  if (path.length === 0) return [resolved]
  const [head, ...rest] = path
  const branches: Json[] = Array.isArray(resolved.anyOf) ? resolved.anyOf : []
  const direct: Json[] = []
  if (typeof head === "number") {
    if (resolved.items) direct.push(...findNodes(doc, resolved.items, rest))
  } else if (resolved.properties?.[head]) {
    direct.push(...findNodes(doc, resolved.properties[head], rest))
  } else if (resolved.additionalProperties && typeof resolved.additionalProperties === "object") {
    direct.push(...findNodes(doc, resolved.additionalProperties, rest))
  }
  for (const branch of branches) direct.push(...findNodes(doc, branch, path))
  return direct
}
function markRefinements(
  doc: SchemaDoc,
  entries: Record<string, Json>,
  refuses: (name: string, value: unknown) => boolean,
) {
  for (const name of Object.keys(entries)) {
    const base = sample(doc, entries[name])
    const baseRefused = refuses(name, base)
    if (baseRefused) continue
    for (const place of leafPaths(base).filter((item) => item.length > 0)) {
      const leaf = getAt(base, place)
      if (typeof leaf === "string" && leaf !== "") {
        if (refuses(name, replaceAt(base, place, ""))) for (const node of findNodes(doc, entries[name], place)) node.minLength = 1
      } else if (Array.isArray(leaf) && leaf.length > 0) {
        if (refuses(name, replaceAt(base, place, []))) for (const node of findNodes(doc, entries[name], place)) node.minItems = 1
      }
    }
  }
}
function getAt(value: unknown, path: (string | number)[]): unknown {
  return path.reduce<unknown>((current, step) => (current as Record<string | number, unknown>)?.[step], value)
}

// Marks the named structs that keep the keys they do not name: an object with named properties and an index signature
// (the native provider settings, for one). Effect's representation says which structs those are. Every other struct
// drops its unknown keys when the loader decodes it, so it gets no mark. An open struct without a name has no place
// in the export, so it stops the recording.
function markOpenStructs(doc: SchemaDoc, representation: Json) {
  const references: Record<string, Json> = representation.references
  const seen = new Set<string>()
  const visit = (node: Json, owner: string | undefined): void => {
    if (!node || typeof node !== "object") return
    if (node._tag === "Reference") {
      if (seen.has(node.$ref)) return
      seen.add(node.$ref)
      return visit(references[node.$ref], node.$ref)
    }
    if (node._tag === "Objects") {
      if (node.indexSignatures.length > 0 && node.propertySignatures.length > 0) {
        if (owner === undefined || !doc.definitions[owner]) throw new Error("an open struct without a name cannot be exported")
        doc.definitions[owner]["x-open"] = true
      }
      for (const property of node.propertySignatures) visit(property.type, undefined)
      for (const index of node.indexSignatures) visit(index.type, undefined)
    } else if (node._tag === "Union") {
      for (const member of node.types) visit(member, undefined)
    } else if (node._tag === "Arrays") {
      for (const element of node.elements) visit(element, undefined)
      for (const rest of node.rest) visit(rest, undefined)
    } else if (node._tag === "Suspend") {
      visit(node.thunk, undefined)
    }
  }
  visit(references[representation.representation.$ref], representation.representation.$ref)
}

const infoEntries = (infoDoc.definitions["Config.InfoEncoded"] as Json).properties as Record<string, Json>
markRefinements(infoDoc, infoEntries, (name, value) => {
  const result = ConfigNormalize.normalize({ [name]: value })
  if (result.type === "rejected") return true
  return result.diagnostics.some((item) => item.kind === "invalid" && item.path[0] === name)
})
const agentEntries = (agentDoc.definitions["Config.AgentEncoded"] as Json).properties as Record<string, Json>
markRefinements(agentDoc, agentEntries, (name, value) => {
  const outcomes = ConfigSessionAgents.sessionAgentOutcomes({ worker: { [name]: value, prompt: "Answer briefly." } })
  return outcomes.some(({ outcome }) => outcome._tag === "Rejected")
})
// Duration strings (Schema.DurationFromString) decode with Effect's grammar, which the export does not show; the
// grammar of packages/core/node_modules/effect Duration.js is written into the string branch of each such field.
const DURATION_PATTERN =
  "^(?:Infinity|-Infinity|-?[0-9]+(?:\\.[0-9]+)?\\s+(?:nanos?|micros?|millis?|seconds?|minutes?|hours?|days?|weeks?))$"
function markDuration(doc: SchemaDoc, node: Json) {
  const resolved = resolveNode(doc, node)
  if (!resolved) return
  const branches: Json[] = Array.isArray(resolved.anyOf) ? resolved.anyOf : [resolved]
  for (const branch of branches) {
    if (branch.type === "string" && !Array.isArray(branch.enum)) branch.pattern = DURATION_PATTERN
  }
}
const experimentalNode = (infoDoc.definitions["Config.InfoEncoded"] as Json).properties.experimental
markDuration(infoDoc, resolveNode(infoDoc, experimentalNode).properties.location_idle_timeout)
const warmingNode = (infoDoc.definitions["Config.WarmingEncoded"] as Json).properties
markDuration(infoDoc, warmingNode.interval)
markDuration(infoDoc, warmingNode.duration)
markOpenStructs(infoDoc, Schema.toRepresentation(ConfigSchema.Info as never))
markOpenStructs(agentDoc, Schema.toRepresentation(ConfigAgent.Info as never))
write("../../src/schema/config.json", infoDoc)
write("../../src/schema/agent.json", agentDoc)

// Top-level settings: each key gets every wrong value, and sampled nested places get a few more.
const infoProps = (infoDoc.definitions["Config.InfoEncoded"] as Json).properties as Record<string, Json>
const wrongCases: Record<string, unknown>[] = []
for (const key of Object.keys(infoProps)) {
  for (const wrong of WRONG_VALUES) wrongCases.push({ [key]: wrong })
  const base = sample(infoDoc, infoProps[key])
  const places = leafPaths(base).filter((place) => place.length > 0)
  for (let round = 0; round < 3 && places.length > 0; round++) {
    const place = pick(places)
    wrongCases.push({ [key]: replaceAt(base, place, pick(WRONG_VALUES)) })
  }
}
const wrongGolden = wrongCases.map((input) => {
  const result = ConfigNormalize.normalize(input)
  if (result.type === "rejected") return { input, type: "rejected", kept: [], invalid: [] }
  const kept = Object.keys(result.encoded).filter((key) => Object.hasOwn(infoProps, key)).sort()
  const invalid = result.diagnostics
    .filter((item) => item.kind === "invalid")
    .map((item) => item.path)
  return { input, type: "normalized", kept, invalid }
})
write("normalize-schema.json", wrongGolden)

// Session agents: one agent field at a time gets a plausible value or a wrong one, on top of the prompt only.
const agentProps = (agentDoc.definitions["Config.AgentEncoded"] as Json).properties as Record<string, Json>
const agentCases: Record<string, unknown>[] = []
for (const name of Object.keys(agentProps)) {
  agentCases.push({ worker: { [name]: sample(agentDoc, agentProps[name]) } })
  for (let round = 0; round < 3; round++) agentCases.push({ worker: { [name]: pick(WRONG_VALUES) } })
}
for (let index = 0; index < 20; index++) {
  const name = pick(Object.keys(agentProps))
  agentCases.push({ worker: { [name]: pick(WRONG_VALUES), other: sample(agentDoc, agentProps[name]) } })
}
const withPrompt = agentCases.map((input) => ({ worker: { ...(input.worker as object), prompt: "Answer briefly." } }))
// A definition with a key the agent schema does not know, and no key only the native shape has, is a legacy agent.
// The legacy (V1) translation is not ported in Rust yet, so those cases are marked and must be refused there.
const nativeOnly = ["permissions", "request", "system", "disabled"]
const agentGolden = withPrompt.map((input) => {
  const entry = (input.worker ?? {}) as Record<string, unknown>
  const legacy =
    Object.keys(entry).some((key) => key !== "prompt" && !Object.hasOwn(agentProps, key)) &&
    !nativeOnly.some((key) => Object.hasOwn(entry, key))
  const outcomes = ConfigSessionAgents.sessionAgentOutcomes(input).map(({ name, outcome }) => ({
    name,
    tag: outcome._tag,
  }))
  return { input, legacy, outcomes }
})
write("session-agents-schema.json", agentGolden)

// ---------- front matter (YAML) against js-yaml through gray-matter ----------
// A value that js-yaml types as a date, number, boolean or null is recorded with its type, so the Rust reader must
// produce the same type or refuse the file.
function typed(value: unknown): unknown {
  if (value instanceof Date) return { $date: value.toISOString() }
  if (typeof value === "number" && !Number.isFinite(value)) return { $number: String(value) }
  if (value instanceof Uint8Array) return { $binary: Buffer.from(value).toString("hex") }
  if (Array.isArray(value)) return value.map(typed)
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, typed(item)]))
  }
  return value
}

const YAML_LINES: [string, string][] = [
  ["steps", "1"], ["steps", "012"], ["steps", "0x1F"], ["steps", "0o17"], ["steps", "1_000"], ["steps", "3.0"],
  ["steps", "+5"], ["steps", "-2"], ["steps", "1e3"], ["steps", ".inf"], ["steps", ".nan"], ["steps", "0b101"],
  ["steps", "1:20"], ["steps", "~"], ["steps", "null"], ["steps", "\"7\""],
  ["hidden", "true"], ["hidden", "yes"], ["hidden", "no"], ["hidden", "on"], ["hidden", "off"], ["hidden", "Yes"],
  ["hidden", "y"], ["hidden", "True"], ["hidden", "FALSE"], ["hidden", "'true'"],
  ["description", "plain text"], ["description", "2026-12-29"], ["description", "2026-12-29T10:00:00Z"],
  ["description", "2026-1-2"], ["description", "'quoted: colon'"], ["description", "\"esc \\n tab\""],
  ["description", "[Tag] text"], ["description", "a: b"], ["description", "#comment-looking"], ["description", "null"],
  ["description", "~"], ["description", "1.0"], ["description", "0.1e-2"],
  ["description", "|\n  block one\n  block two"], ["description", ">\n  folded\n  text"], ["description", "|-\n  keep"],
  ["description", "\"unterminated"], ["description", "'unterminated"],
  ["mode", "subagent"], ["mode", "primary"], ["mode", "Subagent"],
  ["color", "\"#abcdef\""], ["color", "#abcdef"], ["color", "primary"],
  ["model", "acme/model-one"], ["model", "{providerID: acme, model: m}"], ["model", "[a, b]"],
  ["skills", "[one, two]"], ["skills", "[one, 2, true]"], ["skills", "- one\n  - two"], ["skills", "- 3"],
  ["permission", "{bash: allow, edit: deny}"], ["permission", "{bash: 'x'}"], ["permission", "{bad"],
  ["memory", "project"], ["memory", "other"], ["x_note", "&anchor value"], ["x_note", "*anchor"],
  ["\"quoted key\"", "1"], ["123", "numeric key"], ["x_merge", "<<: 1"],
]
const YAML_EXTRAS = [
  "base: &base {a: 1}\nderived:\n  <<: *base",
  "steps: 1\nsteps: 2",
  "description: one\n\tdescription: tabbed",
  "\tdescription: tab indented",
  "description: \"a\"\n  continued",
  "- just\n- a list",
  "just text without a key",
  "description: value\n# trailing comment",
  "description: x # inline comment",
  "steps: 1\r\ndescription: crlf",
  "",
]
const yamlCases: string[] = []
for (let index = 0; index < 160; index++) {
  const lines: string[] = []
  if (index % 16 === 15) {
    lines.push(pick(YAML_EXTRAS))
  } else {
    const count = 1 + Math.floor(random() * 3)
    const used = new Set<string>()
    for (let step = 0; step < count; step++) {
      const [key, value] = pick(YAML_LINES)
      if (used.has(key)) continue
      used.add(key)
      lines.push(`${key}: ${value}`)
    }
  }
  const engine = index % 40 === 39 ? "---js\n" : "---\n"
  yamlCases.push(`${engine}${lines.join("\n")}\n---\nBody text.\n`)
}
// Further cases: hand-written documents for dates, numbers, booleans, keys, merges and duplicates, and seeded
// combinations of plain scalars. A separate seed keeps the cases above unchanged.
const YAML_DOCS = [
  "when: 2026-12-29", "when: 2026-12-29 10:00:00", "when: 2026-12-29T10:00:00.5+02:00", "when: 2026-12-29t1:2:3Z",
  "when: 2026-12-29 10:00:00 -05", "when: 1999-02-30", "when: 0050-01-01", "when: 2026-13-01",
  "when: 9999-12-31T23:59:59.999-01:30", "items:\n  - 2026-12-29\n  - .nan\n  - 1_000",
  "flow: [1, 2026-12-29, .inf, yes]", "flow: {a: 1_0, b: 0x1F, c: 0o17}", "n: 0b1010", "n: 0b", "n: 0x", "n: 017",
  "n: 019", "n: 08", "n: -0", "n: +12", "n: 1_000_000", "n: 1__0", "n: _1", "n: 1_", "n: 1.5e3", "n: .5", "n: 5.",
  "n: -.inf", "n: +.Inf", "n: .NAN", "n: -.nan", "n: 1:30", "n: 1:60", "n: 1:30.5", "n: 12:30:45", "n: 1e400",
  "n: 9007199254740993", "n: 0.0.1", "n: e5", "a: On\nb: Y\nc: TRUE", "a: ~\nb: Null\nc: NULL\nd: nul",
  "01: first\n1.0: second", "01: first\n2: second", "0x10: sixteen\ntrue: t\nnull: n", "~: tilde\n.nan: nan",
  "base: &b\n  a: 1\nd:\n  <<: *b\n  c: 2", "base: &b\n  a: 1\nd:\n  c: 3\n  <<: *b",
  "base: &b\n  a: 1\nlist: &l\n  x: 1\nd:\n  <<: [*b, *l]", "d:\n  <<: 1", "d:\n  <<: [1, 2]", "d:\n  <<: *missing",
  "d: *missing", "a: &x 1\nb: *x", "d:\n  <<: {a: 1}\n  <<: {b: 2}", "d:\n  x: 1\n  x: 2",
  "d:\n  x:\n    y: 1\n    y: 2", "\"<<\": quoted merge key", "k: 'single'\nj: \"double\\tescape\"",
  "description: first\n  second", "description: |\n  block\n  when: 2026-01-01", "description: >\n  folded\n  text\n",
  "a: [1, [2, 3]]\nb: {c: {d: [true, null]}}", "a: 1\r\nb: 2026-12-29\r\n", "a: \"x\"  # comment: here",
  "n: 0o7", "n: 0_1", "n: 00", "n: 1e+3", "n: 1E-3", "n: -1_0.5", "n: 2026-12-29 10:00", "n: 12e",
  "- one\n- 2026-12-29", "a:\n  b:\n    c: .inf\n  d: 0x_1", "a: 1\n  b: 2",
];
let yamlSeed = 9090
const yamlRandom = () => {
  yamlSeed = (yamlSeed * 1103515245 + 12345) & 0x7fffffff
  return yamlSeed / 0x80000000
}
// Explicit tags. js-yaml types a tagged scalar by its tag and refuses a value the tag cannot hold. Each case is a
// separate document so that one refusal does not hide the others.
const YAML_TAGGED = [
  "a: !!str 123", "a: !!str true", "a: !!str \"quoted\"", "a: !!int 42", "a: !!int \"0x1F\"", "a: !!int abc",
  "a: !!int 1.5", "a: !!float 1", "a: !!float .inf", "a: !!bool yes", "a: !!bool true", "a: !!null ~",
  "a: !!null x", "a: !!binary aGVsbG8=", "a: !!binary \"!!!\"", "a: !foo bar", "a: !<tag:example.com,2000:thing> x",
  "seq: !!seq [1, 2]", "map: !!map {a: 1}",
];
// Multi-line quoted values whose continuation lines are less indented than their key. js-yaml reads them.
const YAML_QUOTED_MULTILINE = [
  'description: "first line\nsecond line"', "description: 'first\nsecond'", 'description: "a\n\n  b"\nsteps: 2',
];
const YAML_VALUES = ["0x2A", "1_0", "2026-12-29", "2026-12-29 1:02:03", ".inf", ".NaN", "1:20", "010", "+3", "yes", "~", "'7'", "7.0", "1e2", "true"]
const YAML_KEYS = ["n", "when", "flag", "items", "d", "steps"]
yamlCases.push(...YAML_DOCS.map((body) => `---\n${body}\n---\nBody text.\n`))
yamlCases.push(...YAML_TAGGED.map((body) => `---\n${body}\n---\nBody text.\n`))
yamlCases.push(...YAML_QUOTED_MULTILINE.map((body) => `---\n${body}\n---\nBody text.\n`))
for (let index = 0; index < 40; index++) {
  const lines: string[] = []
  const used = new Set<string>()
  const count = 1 + Math.floor(yamlRandom() * 4)
  for (let step = 0; step < count; step++) {
    const key = YAML_KEYS[Math.floor(yamlRandom() * YAML_KEYS.length)]!
    if (used.has(key)) continue
    used.add(key)
    lines.push(`${key}: ${YAML_VALUES[Math.floor(yamlRandom() * YAML_VALUES.length)]!}`)
  }
  yamlCases.push(`---\n${lines.join("\n")}\n---\nBody text.\n`)
}
const yamlGolden = yamlCases.map((content) => {
  try {
    const parsed = ConfigMarkdown.parse(content)
    return { content, type: "ok", data: typed(parsed.data) }
  } catch {
    return { content, type: "refused" }
  }
})
write("front-matter.json", yamlGolden)

fs.rmSync(scratch, { recursive: true, force: true })
console.log(`golden cases written to ${outDir}`)

// ---------- legacy (V1) settings: agent, mode, command, provider, plugin, small_model, attachment, integration.use ----------
// A separate seeded generator, so the goldens above stay byte-identical.
let legacySeed = 4242
function legacyRandom() {
  legacySeed = (legacySeed * 1103515245 + 12345) & 0x7fffffff
  return legacySeed / 0x80000000
}
const lpick = <T>(items: readonly T[]): T => items[Math.floor(legacyRandom() * items.length)]!
const lchance = (p: number) => legacyRandom() < p
const LEGACY_MODELS = ["acme/one", "acme/one#fast", "acme/two#", "bad", "acme/a/b", "/x", "team/model#hi#there", "acme/m#", "acme/m#hi"]
const LEGACY_NAMES = ["build", "scout", "title", "review", "x"]

function legacyAgent(): Record<string, unknown> {
  const agent: Record<string, unknown> = {}
  if (lchance(0.6)) agent.model = lpick(LEGACY_MODELS)
  if (lchance(0.3)) agent.variant = lpick(["fast", "", "a#b", "high"])
  if (lchance(0.3)) agent.temperature = lpick([0, 0.5, 1])
  if (lchance(0.2)) agent.top_p = lpick([0.9, 1])
  if (lchance(0.5)) agent.prompt = lpick(["Be brief.", "Review carefully."])
  if (lchance(0.4)) agent.tools = lpick([{ bash: true, write: false }, { read: false, patch: true, grep: true }, {}])
  if (lchance(0.2)) agent.disable = lpick([true, false])
  if (lchance(0.5)) agent.description = lpick(["Scout the repo", "Writer"])
  if (lchance(0.4)) agent.mode = lpick(["subagent", "primary", "all", "bogus"])
  if (lchance(0.2)) agent.hidden = lpick([true, false])
  if (lchance(0.3)) agent.options = { seed: 1, extra: "x" }
  if (lchance(0.3)) agent.color = lpick(["#abcdef", "primary", "error", "#12345", "#ABCDEF"])
  if (lchance(0.3)) agent.steps = lpick([1, 3, 10, 0, -1])
  if (lchance(0.1)) agent.maxSteps = lpick([2, 5])
  if (lchance(0.4))
    agent.permission = lpick([
      "allow",
      "ask",
      { bash: "allow", edit: { "*.md": "ask", "*": "deny" } },
      { "*": "ask", question: "allow" },
      { question: { "*": "allow" } },
      { doom_loop: "deny", "*": "allow" },
      { bash: "bogus" },
    ])
  if (lchance(0.3)) agent.skills = lpick([["one"], ["two", "three"], []])
  if (lchance(0.2)) agent.memory = lpick(["user", "project", "other"])
  if (lchance(0.2)) agent.extra_field = lpick([1, "text", { deep: true }])
  return agent
}

function legacyCommand(): Record<string, unknown> {
  const command: Record<string, unknown> = { template: lpick(["Say hi $1", "!`id`", "Run !$ARGUMENTS now", "", "plain"]) }
  if (lchance(0.5)) command.description = lpick(["Greets", "Runs"])
  if (lchance(0.4)) command.agent = lpick(["build", "scout"])
  if (lchance(0.5)) command.model = lpick(LEGACY_MODELS)
  if (lchance(0.3)) command.variant = lpick(["fast", "", "a#b"])
  if (lchance(0.4)) command.subtask = lpick([true, false, "yes"])
  if (lchance(0.1)) command.template = 3
  return command
}

function legacyProvider(): Record<string, unknown> {
  const provider: Record<string, unknown> = {}
  if (lchance(0.5)) provider.api = lpick(["https://example.invalid/v1", ""])
  if (lchance(0.5)) provider.name = lpick(["Acme", "Local"])
  if (lchance(0.3)) provider.env = lpick([["ACME_KEY"], ["AZURE_COGNITIVE_SERVICES_RESOURCE_NAME", "OTHER"]])
  if (lchance(0.6)) provider.npm = lpick(["@ai-sdk/openai-compatible", "@ai-sdk/openai", "@yukioshi/ai/native", "aisdk:made-up-pkg", "made-up-pkg"])
  if (lchance(0.3)) provider.whitelist = ["m"]
  if (lchance(0.6)) {
    const options: Record<string, unknown> = {}
    if (lchance(0.5)) options.apiKey = "made-up-key"
    if (lchance(0.5)) options.baseURL = lpick(["https://example.invalid/base", ""])
    if (lchance(0.4)) options.setCacheKey = lpick([true, false])
    if (lchance(0.3)) options.enterpriseUrl = "https://example.invalid"
    if (lchance(0.3)) options.timeout = lpick([5000, false, 0])
    if (lchance(0.3)) options.headers = lpick([{ "x-team": "made-up" }, { "x-team": 1 }, "bad"])
    if (lchance(0.3)) options.body = lpick([{ temperature_hint: 1 }, "bad"])
    if (lchance(0.2)) options.custom = lpick([true, "y"])
    provider.options = options
  }
  if (lchance(0.6)) {
    const models: Record<string, unknown> = {}
    for (let index = 0; index < 1 + Math.floor(legacyRandom() * 2); index++) {
      const model: Record<string, unknown> = {}
      if (lchance(0.5)) model.name = "Made Up Model"
      if (lchance(0.3)) model.family = "made"
      if (lchance(0.3)) model.interleaved = lpick([true, false, "reasoning_content", { field: "reasoning_text" }, { field: 3 }])
      if (lchance(0.5)) model.cost = { input: 1, output: 2, cache_read: 0.1, cache_write: lpick([0.2, undefined]), context_over_200k: lpick([undefined, { input: 3, output: 4, cache_read: 0.3 }]) }
      if (lchance(0.5)) model.limit = { context: lpick([1000.7, 8000]), input: 500, output: lpick([100, undefined]) }
      if (lchance(0.4)) model.modalities = { input: ["text", "image"], output: lpick([["text"], ["audio"]]) }
      if (lchance(0.4)) model.tool_call = lpick([true, false])
      if (lchance(0.2)) model.status = lpick(["deprecated", "active", "beta"])
      if (lchance(0.3)) model.provider = { npm: lpick(["@ai-sdk/openai-compatible", "@ai-sdk/openai"]), api: "https://example.invalid/m" }
      if (lchance(0.4)) model.options = lpick([{ reasoningEffort: "high", extra: 1 }, { thinking: { blockBinding: false, budget: 2 } }, { reasoningConfig: { blockBinding: false } }, { thinking: { blockBinding: false } }])
      if (lchance(0.3)) model.headers = { h: "v" }
      if (lchance(0.3)) model.variants = { hi: { disabled: true, reasoningEffort: "high" }, lo: { reasoningEffort: "low" } }
      if (lchance(0.2)) model.release_date = "2026-01-01"
      models[lpick(["m", "fast", "deep"]) + index] = model
    }
    provider.models = models
  }
  return provider
}

function legacyPolicy(): Record<string, unknown> {
  return {
    action: lpick(["integration.use", "integration.use", "provider.use"]),
    resource: lpick(["mcp:docs", "skill:learn", "plugin:p", "mcp:", "other:x", "x", "mcp:a:b", "mcp", "integration:mcp:docs"]),
    effect: lpick(["allow", "deny"]),
  }
}

const legacyCases: Record<string, unknown>[] = []
const LEGACY_KINDS: [string, (index: number) => Record<string, unknown>][] = [
  ["agent", () => ({ agent: Object.fromEntries(Array.from({ length: 1 + Math.floor(legacyRandom() * 2) }, () => [lpick(LEGACY_NAMES), legacyAgent()])) })],
  ["mode", () => ({ mode: Object.fromEntries(Array.from({ length: 1 + Math.floor(legacyRandom() * 2) }, () => [lpick(LEGACY_NAMES), legacyAgent()])) })],
  ["command", () => ({ command: Object.fromEntries(Array.from({ length: 1 + Math.floor(legacyRandom() * 2) }, () => [lpick(LEGACY_NAMES), legacyCommand()])) })],
  ["provider", () => ({ provider: Object.fromEntries(Array.from({ length: 1 + Math.floor(legacyRandom() * 2) }, () => [lpick(["acme", "azure-cognitive-services", "google-vertex-anthropic", "local"]), legacyProvider()])) })],
  ["plugin", () => ({ plugin: Array.from({ length: 1 + Math.floor(legacyRandom() * 4) }, () => lpick(["./a.js", "made-up-plugin", ["@acme/plug", { x: 1 }], 4, ["bad"], ["p", {}, "extra"], ["q", "not-object"], [], { package: "p" }])) })],
  ["small_model", () => ({ small_model: lpick(LEGACY_MODELS.concat(["acme/small", "acme/small#high"])), ...(lchance(0.5) ? { agent: { title: { prompt: "Name it." } } } : {}) })],
  ["attachment", () => ({ attachment: lpick([{ image: { auto_resize: true, max_width: 800 } }, { image: { max_width: 0 } }, { image: false }, { video: true }, "bad", { image: { auto_resize: false, max_base64_bytes: 1000 } }]) })],
  ["integration", () => ({ policies: Array.from({ length: 1 + Math.floor(legacyRandom() * 3) }, () => ({ ...legacyPolicy(), effect: "deny" })), ...(lchance(0.4) ? { experimental: { policies: [legacyPolicy()] } } : {}) })],
]
for (const [, make] of LEGACY_KINDS) {
  for (let index = 0; index < 30; index++) legacyCases.push(make(index))
}
for (let index = 0; index < 60; index++) {
  const mixed: Record<string, unknown> = {}
  for (const [, make] of LEGACY_KINDS) if (lchance(0.35)) Object.assign(mixed, make(index))
  if (lchance(0.5)) Object.assign(mixed, { model: "acme/native", providers: { native: { name: "Native" } } })
  if (lchance(0.4)) Object.assign(mixed, { agents: { build: { model: "acme/native" } } })
  if (lchance(0.3)) Object.assign(mixed, { commands: { build: { template: "native $1" } } })
  legacyCases.push(mixed)
}
const legacyGolden = legacyCases.map((input) => {
  const result = ConfigNormalize.normalize(input)
  return result.type === "normalized"
    ? { input, type: "normalized", encoded: result.encoded, diagnostics: result.diagnostics.map((item) => ({ kind: item.kind, path: item.path, message: item.message })) }
    : { input, type: "rejected" }
})
write("normalize-legacy.json", legacyGolden)
