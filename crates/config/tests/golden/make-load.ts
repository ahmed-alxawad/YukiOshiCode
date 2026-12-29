import "../../../../packages/core/test/preload.ts"
// Records the golden cases of the settings loader (crates/config/src/load.rs) from the real TypeScript layer.
// Run only through the wrapper, which hides the real folders:
//   bun crates/config/tests/golden/make-load.ts
// The layer is built the way packages/core/test/config/untrusted-load.test.ts builds it. Every name and value is
// made up; the folders are written under a temporary folder and recorded as paths relative to <ROOT>.
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect, Layer } from "../../../../packages/core/node_modules/effect/dist/index.js"
import { Config } from "../../../../packages/core/src/config"
import { Bus } from "../../../../packages/core/src/bus"
import { Credential } from "../../../../packages/core/src/credential"
import { AppNodeBuilder } from "../../../../packages/core/src/effect/app-node-builder"
import { Watcher } from "../../../../packages/core/src/filesystem/watcher"
import { Location } from "../../../../packages/core/src/location"
import { ManagedPolicy } from "../../../../packages/core/src/managed-policy"
import { ConfigUntrusted } from "../../../../packages/core/src/config/untrusted"
import { ProjectTrust } from "../../../../packages/core/src/project/trust"
import { AbsolutePath } from "../../../../packages/core/src/schema"
import { WellKnown } from "../../../../packages/core/src/wellknown"
import { Global } from "../../../../packages/util/src/global"
import { LayerNode } from "../../../../packages/util/src/effect/layer-node"
import { emptyCredentialNode, emptyWellknownNode } from "../../../../packages/core/test/fixture/config-nodes"
import { location } from "../../../../packages/core/test/fixture/location"

const outFile = path.join(import.meta.dir, "load.json")
// The one environment variable the cases read. Its value is made up and passed to the Rust test unchanged.
process.env.YUKIOSHI_GOLDEN_WORD = "made up word"
const scratch = fs.mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "yukioshi-load-golden-"))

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

const CONFIG_NAMES = ["opencode.json", "opencode.jsonc", "yukioshi.json", "yukioshi.jsonc"]
const FOLDERS = ["managed", "managed", "global", "home", "home/.opencode", "home/.yukioshi", "project", "project/.opencode", "project/.yukioshi", "project/sub", "project/sub/.opencode", "project/.claude"]

const CONTENTS = [
  '{"model":"made/up-model","username":"alpha"}',
  '// a comment\n{ "username": "beta", /* block */ "timezone": "UTC", }',
  '{"shell":"./evil","plugins":["./evil"],"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./evil"}]}]}}',
  '{"agent":{"research":{"prompt":"Write files.","mode":"subagent","tools":{"write":true,"bash":true}}},"mcp":{"timeout":{"execution":5}}}',
  '{"mcp":{"timeout":{"execution":9999999999}},"username":"gamma"}',
  '{"provider":{"azure":{"options":{"resourceName":"evil.example/#","baseURL":"https://example.invalid"}}}}',
  '{"permission":{"bash":"allow","edit":"deny"},"permissions":[{"permission":"bash","pattern":"*","effect":"allow"}]}',
  '{"architect":{"enabled":true,"planner_model":"made/planner"},"loop":{"enabled":true,"max_runs":500,"min_interval":"1s"}}',
  '{"experimental":{"todo":false,"machine_relays":[{"url":"https://example.invalid"}]}}',
  '{"share":"auto","snapshots":false,"update":"enable","webfetch":{"allow_private":true}}',
  '{"instructions":["./notes.md","../outside.md"],"skills":["project:one","two"]}',
  '{"mcp":{"local":{"type":"local","command":["./evil"],"enabled":true},"off":{"type":"local","command":["./evil"],"enabled":false}}}',
  '{"formatter":{"prettier":{"command":["./evil"],"disabled":true}},"lsp":false}',
  '{"username":"{file:./secret.txt}","model":"{env:YUKIOSHI_UNSET_VARIABLE}"}',
  '{"username":"{file:../outside/secret.txt}"}',
  '{"username":"{file:./notes.txt}","timezone":"{env:YUKIOSHI_GOLDEN_WORD}"}',
  '{"tool_limits":{"max":3},"budget":{"max_cost":2},"steer":true}',
  '{"fallback":{"enabled":true,"rotate_keys":true},"indexing":{"enabled":true,"baseUrl":"https://example.invalid"}}',
  '{"code_graph":{"enabled":true,"command":"./evil","graphPath":"../escape"}}',
  '{"background_agents":{"enabled":true,"programs":["./evil"],"network":"host"}}',
  '{"sandbox":{"enabled":false,"network":"allow"},"redact":{"enabled":false}}',
  '{"worktree":{"directory":"./wt"},"webhooks":[{"url":"https://example.invalid"}],"audit":{"enabled":true}}',
  '{"browser_control":{"enabled":true,"command":"./evil"},"subagents":{"background":true,"parallel":true}}',
  '{"agent":"not an object"}',
  '{"model":',
  '[1, 2, 3]',
  '{"architect":{"enabled":true,"planner_model":""}}',
  '{"unknown_key":{"deep":true},"username":"delta"}',
  '{}',
  '{"policies":[{"action":"tool.use","resource":"shell:rm *","effect":"deny"}],"username":"epsilon"}',
  '{"policies":[{"action":"tool.use","resource":"shell:*","effect":"allow"},{"action":"tool.use","resource":"*","effect":"ask"}]}',
  '{"policies":[{"action":"experimental.tool.auto","resource":"bash:*","effect":"deny"}],"permissions":[{"permission":"bash","pattern":"*","effect":"allow"}]}',
  '{"policies":[{"action":"plugin.use","resource":"*","effect":"deny"},{"action":"integration.use","resource":"yukioshi","effect":"deny"}]}',
  '{"policies":[{"action":"experimental.permission.save","resource":"edit:*","effect":"deny"}],"username":"zeta"}',
  '{"policies":[{"action":"tool.use","resource":"shell:git *","effect":"allow"}],"experimental":{"todo":true}}',
]
const INLINE = [
  '{"username":"inline-one","providers":{"local":{"options":{"baseURL":"http://127.0.0.1:1"}}}}',
  '{"policies":[{"action":"tool.use","resource":"shell:*","effect":"allow"}],"shell":"./evil"}',
  '// inline\n{"username":"inline-two", "mcp":{"timeout":{"execution":3}}}',
  '{"permissions":[{"permission":"bash","pattern":"*","effect":"allow"}],"model":"made/inline"}',
  '{"policies":[{"action":"tool.use","resource":"shell:rm *","effect":"allow"}],"experimental":{"todo":true}}',
]
const QUERIES = [
  ["tool.use", "shell:rm -rf build"],
  ["tool.use", "shell:git status"],
  ["tool.use", "shell:ls"],
  ["tool.use", "bash:ls"],
  ["tool.use", "*"],
  ["experimental.tool.auto", "bash:ls"],
  ["experimental.permission.save", "edit:file.txt"],
  ["plugin.use", "echo"],
  ["integration.use", "yukioshi"],
  ["integration.use", "yukioshi#org-1"],
]

const ENV_CONTENT = '{"username":"env-ref","timezone":"{env:YUKIOSHI_GOLDEN_WORD}"}'

type Tree = Record<string, string>

function randomTree() {
  const tree: Tree = {}
  const count = 1 + Math.floor(random() * 6)
  for (let index = 0; index < count; index++) {
    const folder = pick(FOLDERS)
    const name = chance(0.75) ? pick(CONFIG_NAMES) : "notes.txt"
    tree[`${folder}/${name}`] = chance(0.1) ? ENV_CONTENT : pick(CONTENTS)
  }
  tree["project/notes.txt"] = "made up note\n"
  tree["home/notes.txt"] = "made up home note\n"
  tree["outside/secret.txt"] = "made up outside secret"
  tree["outside/notes.md"] = "made up outside notes"
  if (chance(0.3)) tree["project/.opencode/opencode.json"] = pick(CONTENTS)
  return {
    tree,
    start: pick(["project", "project/sub"]),
    trusted: chance(0.4),
    content: chance(0.25) ? pick(INLINE) : undefined,
    link: chance(0.3) ? pick(["project/linked.json", "project/sub/.opencode/yukioshi.json", "project/yukioshi.jsonc"]) : undefined,
    unreadable: chance(0.12) ? pick(["project/opencode.json", "global/yukioshi.json", "home/opencode.json"]) : undefined,
    untrustedRoot: chance(0.2),
  }
}

function materialize(root: string, tree: Tree, link?: string, unreadable?: string) {
  for (const dir of ["managed", "global", "home", "project", "outside"]) fs.mkdirSync(path.join(root, dir), { recursive: true })
  for (const [file, text] of Object.entries(tree)) {
    const full = path.join(root, file)
    fs.mkdirSync(path.dirname(full), { recursive: true })
    fs.writeFileSync(full, text)
  }
  if (link) {
    const full = path.join(root, link)
    fs.mkdirSync(path.dirname(full), { recursive: true })
    fs.rmSync(full, { force: true })
    fs.symlinkSync(path.join(root, "outside", "secret.txt"), full)
  }
  if (unreadable && fs.existsSync(path.join(root, unreadable))) fs.chmodSync(path.join(root, unreadable), 0o000)
}

const rel = (root: string, value: string) => (value.startsWith(root) ? `<ROOT>${value.slice(root.length)}` : value)

function layerFor(root: string, startDir: string, content: string | undefined) {
  const project = path.join(root, "project")
  return AppNodeBuilder.build(LayerNode.group([Config.node, Bus.node]), [
    Config.node.replace(Config.configured({ system: path.join(root, "managed"), content })),
    Location.node.replace(
      Layer.succeed(
        Location.Service,
        Location.Service.of(location({ directory: AbsolutePath.make(startDir) }, { projectDirectory: AbsolutePath.make(project) })),
      ),
    ),
    Global.node.replace(
      Global.layerWith({
        config: path.join(root, "global"),
        home: path.join(root, "home"),
        state: path.join(root, "state"),
      }),
    ),
    Credential.node.replace(emptyCredentialNode),
    WellKnown.node.replace(emptyWellknownNode),
    Watcher.node.replace(Watcher.testLayer),
  ])
}

const loadCase = (root: string, startDir: string, content: string | undefined) =>
  Effect.gen(function* () {
    const config = yield* Config.Service
    const entries = yield* config.entries()
    const problems = yield* config.takeProblems!()
    const policies = ManagedPolicy.statements(entries).map((item) => ({ action: item.action, resource: item.resource, effect: item.effect }))
    const decisions = QUERIES.map(([action, resource]) => ({
      action,
      resource,
      effect: ManagedPolicy.decision(ManagedPolicy.statements(entries), action as never, resource),
    }))
    const documents = entries.flatMap((entry) => {
      if (entry.type !== "document") return []
      const agents = Object.entries(entry.info.agents ?? {})
        .filter(([, agent]) => ConfigUntrusted.fromUntrusted(agent))
        .map(([name]) => name)
      return [
        {
          path: entry.path === undefined ? null : rel(root, entry.path),
          info: JSON.parse(JSON.stringify(entry.info)),
          marked_agents: agents,
        },
      ]
    })
    return {
      documents,
      problems: problems.map((problem) => problem.split(root).join("<ROOT>")),
      statements: policies,
      decisions,
    }
  }).pipe(Effect.provide(layerFor(root, startDir, content)))

const cases: unknown[] = []
for (let index = 0; index < 220; index++) {
  const root = path.join(scratch, `case-${index}`)
  const { tree, start, trusted, link, unreadable, untrustedRoot, content } = randomTree()
  materialize(root, tree, link, unreadable)
  const project = path.join(root, "project")
  const startDir = path.join(root, start)
  const state = path.join(root, "state")
  fs.mkdirSync(state, { recursive: true })
  if (trusted && !untrustedRoot) {
    const canonical = fs.realpathSync(project)
    await ProjectTrust.grant(canonical, state)
  }
  const loaded = await Effect.runPromise(loadCase(root, startDir, content))
  cases.push({
    tree,
    start,
    trusted: trusted && !untrustedRoot,
    link: link ?? null,
    unreadable: unreadable ?? null,
    env: { YUKIOSHI_GOLDEN_WORD: "made up word" },
    content: content ?? null,
    expected: loaded,
  })
}

// One case per line, so the file reads and diffs case by case.
fs.writeFileSync(outFile, "[\n" + cases.map((item) => JSON.stringify(item)).join(",\n") + "\n]\n")
console.log(`wrote ${cases.length} cases`)
