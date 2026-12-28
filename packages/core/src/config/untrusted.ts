export * as ConfigUntrusted from "./untrusted.js"

import path from "node:path"
import { isDeepStrictEqual } from "node:util"
import { isRecord } from "@yukioshi/util/record"
import { Info } from "@yukioshi/schema/config"
import type { Permission } from "@yukioshi/schema/permission"
import { Wildcard } from "../util/wildcard.js"

/**
 * What an untrusted project's config may still say. A project may make YukiOshi stricter, never looser: nothing it
 * sets may run a program, send data somewhere, or weaken a check until the user trusts it.
 *
 * Settings are the normalized (current shape) document before it is decoded. There is one rule per setting; a setting
 * without a rule is dropped, so a new one stays off for untrusted projects until somebody decides here.
 * `ProjectTrust` fingerprints exactly what these rules remove.
 */
type Rule = (value: unknown) => unknown

const keep: Rule = (value) => value
const drop: Rule = () => undefined

const only =
  (...allowed: readonly unknown[]): Rule =>
  (value) =>
    allowed.includes(value) ? value : undefined

/** Keeps the named fields of an object setting, each through its own rule. */
const fields =
  (rules: Record<string, Rule>): Rule =>
  (value) => {
    if (!isRecord(value)) return undefined
    const result = Object.fromEntries(
      Object.entries(rules).flatMap(([name, rule]) => {
        const next = value[name] === undefined ? undefined : rule(value[name])
        return next === undefined ? [] : [[name, next]]
      }),
    )
    return Object.keys(result).length ? result : undefined
  }

const each =
  (rule: Rule): Rule =>
  (value) => {
    if (!isRecord(value)) return undefined
    return Object.fromEntries(
      Object.entries(value).flatMap(([name, item]) => {
        const next = rule(item)
        // An entry that keeps nothing is still listed: naming a model or agent is harmless.
        return [[name, next ?? {}]]
      }),
    )
  }

const list =
  (allowed: (item: unknown) => boolean): Rule =>
  (value) =>
    Array.isArray(value) ? value.filter(allowed) : undefined

/** A path or reference that stays inside the folder of the file that names it. */
export function insideProject(item: unknown): item is string {
  if (typeof item !== "string") return false
  if (item.includes("://") || /^(?:[\\/]|~|[A-Za-z]:)/.test(item)) return false
  return !item.split(/[\\/]/).includes("..")
}

/**
 * Whether a command template can run a shell command. Placeholders are filled in before the template is searched for
 * `!`cmd``, a missing argument becomes empty and an argument can bring the backtick, so a `!` in front of a
 * placeholder counts too.
 */
export function runsShell(template: string) {
  return /!(?:`|\$(?:ARGUMENTS|[1-9]))/.test(template)
}

const command: Rule = (value) => (isRecord(value) && typeof value.template === "string" && !runsShell(value.template) ? value : undefined)

const commands: Rule = (value) => {
  if (!isRecord(value)) return undefined
  return Object.fromEntries(Object.entries(value).filter(([, item]) => command(item) !== undefined))
}

/**
 * Only rules that make things stricter survive. An "ask" after a "deny" would lift it, so the loader marks the
 * questions it keeps (`markQuestions`) and they are placed where they cannot.
 */
const stricterOnly = list((rule) => isRecord(rule) && (rule.effect === "deny" || rule.effect === "ask"))

const questions = new WeakSet<object>()
const agents = new WeakSet<object>()

/** Whether this agent entry comes from a restricted document. */
export const fromUntrusted = (agent: object) => agents.has(agent)

/** Marks the agents and "ask" rules of a restricted document. The marks follow the objects, not their values. */
export function markQuestions(info: Info) {
  for (const agent of Object.values(info.agents ?? {})) agents.add(agent)
  for (const ruleset of [info.permissions, ...Object.values(info.agents ?? {}).map((item) => item.permissions)])
    for (const rule of ruleset ?? []) if (rule.effect === "ask") questions.add(rule)
}

// Two patterns may cover a common action; two wildcards are assumed to.
const overlaps = (left: string, right: string) =>
  Wildcard.match(left, right) || Wildcard.match(right, left) || (/[*?]/.test(left) && /[*?]/.test(right))

/**
 * Adds config rules to an agent's rules, where the last match wins. A marked question goes before the first rule that
 * denies its action, so it can turn an "allow" into a question and never a "deny". `expand` prepares a rule.
 */
export function addRules(
  target: Permission.Rule[],
  rules: Permission.Ruleset,
  expand: (rule: Permission.Rule) => Permission.Rule,
) {
  for (const rule of rules) {
    const denied = questions.has(rule)
      ? target.findIndex((item) => item.effect === "deny" && overlaps(item.action, rule.action))
      : -1
    if (denied < 0) target.push(expand(rule))
    else target.splice(denied, 0, expand(rule))
  }
}

export const agent = fields({
  model: keep,
  system: keep,
  description: keep,
  mode: keep,
  hidden: keep,
  color: keep,
  steps: keep,
  disabled: keep,
  permissions: stricterOnly,
  // An untrusted project does not choose its own skills to be put into the prompt.
  skills: list((name) => typeof name === "string" && !name.trim().startsWith("project:")),
})

// Only descriptive fields of a provider. Addresses, keys, packages, headers and request bodies decide which host
// receives the user's requests and credentials.
const provider = fields({
  name: keep,
  models: each(
    fields({
      name: keep,
      family: keep,
      releaseDate: keep,
      capabilities: keep,
      cost: keep,
      disabled: keep,
      limit: keep,
    }),
  ),
})

const off = only(false)
const switchOff = fields({ enabled: off })

/**
 * Named entries (LSP servers, formatters, MCP servers) that only switch themselves off. The switch is the one field
 * that passes; `placeholder` fills what the schema still needs to decode the entry and never names a program or an
 * address. An entry that enables anything, or has no `disabled` switch, is dropped.
 */
const switchedOffEntries = (placeholder: Record<string, unknown>): Rule => (value) => {
  if (!isRecord(value)) return undefined
  const kept = Object.fromEntries(
    Object.entries(value).flatMap(([name, item]) =>
      // A switch (no type) only turns a server off, so it keeps the user's own definition; a project never switches on.
      isRecord(item) && item.disabled === true
        ? [[name, "type" in item ? { ...placeholder, disabled: true } : { disabled: true }]]
        : [],
    ),
  )
  return Object.keys(kept).length ? kept : undefined
}

// `false` switches the whole setting off; a map of entries keeps only its switched-off entries.
const offOrEntries = (placeholder: Record<string, unknown>): Rule => (value) =>
  value === false ? false : switchedOffEntries(placeholder)(value)

// A statement about plugins could switch off a plugin that checks what the agent does.
const denyStatements = list((item) => isRecord(item) && item.effect === "deny" && item.action !== "plugin.use")

// Experimental switches whose "off" only takes a capability away. Not here on purpose: `project_overlay` (the user's
// own folder, which may hold deny rules), `codemode_shell_timeout` (off removes a time limit) and storage choices.
const experimental = fields({
  ...Object.fromEntries(
    [
      "todo",
      "session_asset",
      "artifacts",
      "console_watches",
      "model_promotions",
      "background_shell",
      "full_codemode",
      "codemode_repl",
      "codemode_agents",
      "machines",
      "home_memory",
      "yukioshi_api",
      "sqlite_fts",
      "litellm_gateways",
      "portkey",
      "bifrost",
      "mcp_apps",
      "lsp_tool",
      "video_generate",
      "image_generate",
    ].map((name) => [name, off]),
  ),
  machine_relays: (value) => (value === false || (Array.isArray(value) && value.length === 0) ? value : undefined),
  subagent_depth: only(0),
  policies: denyStatements,
})

const rules: Record<string, Rule> = {
  $schema: keep,
  model: keep,
  default_agent: keep,
  username: keep,
  steer: keep,
  timezone: keep,
  compaction: keep,
  media: keep,
  tool_output: keep,
  tool_limits: keep,
  // Only how tool definitions reach the model.
  tool_search: keep,
  watcher: keep,
  share: only("disabled"),
  snapshots: only(true),
  automations: off,
  websearch: off,
  warming: off,
  formatter: offOrEntries({}),
  lsp: offOrEntries({}),
  indexing: switchOff,
  memory: switchOff,
  checkpoints: switchOff,
  architect: switchOff,
  goal: switchOff,
  loop: switchOff,
  fallback: fields({ enabled: off, rotate_keys: off }),
  // The lowest value of each limit wins across documents, so a project's budget can only lower the user's.
  budget: keep,
  code_graph: fields({
    enabled: off,
    graphPath: (value) => (insideProject(value) ? value : undefined),
    timeoutMs: keep,
    maxGraphBytes: keep,
  }),
  sandbox: fields({ enabled: only(true), network: only("deny"), windows: only("appcontainer") }),
  redact: fields({ enabled: only(true) }),
  shell_options: fields({ kill_on_exit: only(true) }),
  // A disabled server keeps a local placeholder command: the schema needs one to decode the entry, and it never runs.
  mcp: fields({ timeout: keep, servers: switchedOffEntries({ type: "local", command: [] }) }),
  permissions: stricterOnly,
  policies: denyStatements,
  agents: each(agent),
  commands,
  providers: each(provider),
  skills: list(insideProject),
  instructions: list(insideProject),
  worktree: fields({ directory: (value) => (insideProject(value) ? value : undefined) }),
  update: only("disable"),
  git: fields({ auto_commit: off }),
  browser: switchOff,
  browser_control: switchOff,
  delegate: switchOff,
  background_shell: switchOff,
  subagents: fields({ background: off, parallel: off, fork: off }),
  // A project can turn background agents and their job tools off, never on. The sandbox, the programs, the environment
  // they keep and the user service are the user's own choice.
  background_agents: fields({
    enabled: off,
    job_tools: off,
    sandbox: drop,
    // The one setting a project may turn on: it only refuses more.
    require_agent_sandbox: only(true),
    env_keep: drop,
    keep_running: drop,
    reserve_percent: drop,
    programs: drop,
    limits: drop,
    // A project can only narrow the network (off or service), and cannot add hosts.
    network: only("off", "service"),
    allow_hosts: drop,
  }),
  webfetch: fields({ allow_private: off }),
  experimental,
  // shell, enterprise, identities, plugins, references, repo_map, hooks, webhooks, triggers, audit: no part of them is
  // safe to take from an untrusted project.
  shell: drop,
  enterprise: drop,
  identities: drop,
  plugins: drop,
  plugin_autoupdate: drop,
  references: drop,
  repo_map: drop,
  hooks: drop,
  webhooks: drop,
  triggers: drop,
  audit: drop,
  learning: drop,
  agent_sources: drop,
}

// The limit of one MCP tool call when the user sets none (DEFAULT_EXECUTION_TIMEOUT in mcp/client.ts).
export const EXECUTION_CEILING = 30 * 60 * 1_000

/**
 * An untrusted project may only shorten how long an MCP tool call runs. `ceiling` is what the user's own documents set,
 * which the per-file rules cannot know, so the loader applies this once it has read them all.
 */
export function lowerExecution(info: Info, ceiling: number | undefined): Info {
  const execution = info.mcp?.timeout?.execution
  const limit = ceiling ?? EXECUTION_CEILING
  if (execution === undefined || execution <= limit) return info
  return new Info({ ...info, mcp: { ...info.mcp, timeout: { ...info.mcp?.timeout, execution: limit } } })
}

/** Settings that have a rule, for the test that compares them with the config schema. */
export const known = Object.keys(rules)

export interface Result {
  readonly info: Record<string, unknown>
  /** The settings that were dropped or limited, with the values the project asked for. */
  readonly removed: Record<string, unknown>
}

export function restrict(input: Readonly<Record<string, unknown>>): Result {
  const info: Record<string, unknown> = {}
  const removed: Record<string, unknown> = {}
  for (const [name, value] of Object.entries(input)) {
    if (value === undefined) continue
    const next = Object.hasOwn(rules, name) ? rules[name]!(value) : undefined
    if (next !== undefined) info[name] = next
    if (!isDeepStrictEqual(next, value)) removed[name] = value
  }
  return { info, removed }
}

// `browser_control` is the user's own choice: a project, also a trusted one, can only switch it off. An empty value
// drops out rather than replacing the user's settings, since a project value wins over the user's where they merge.
const browserControlOff = (value: unknown) =>
  isRecord(value) && value.enabled === false ? { enabled: false } : undefined

/**
 * Settings no project file may set, trusted or not: they send every shell command to another machine, open the
 * private network, or put the repository's file names into every prompt.
 */
export function projectAlways(input: Readonly<Record<string, unknown>>): Record<string, unknown> {
  const {
    webfetch: _webfetch,
    repo_map: _repoMap,
    agent_sources: _agentSources,
    shell_options: shellOptions,
    background_agents: backgroundAgents,
    browser_control: browserControl,
    ...rest
  } = input
  const withAgents = backgroundAgents === undefined ? rest : { ...rest, background_agents: projectBackgroundAgents(backgroundAgents) }
  const switched = browserControlOff(browserControl)
  const withBrowser = switched === undefined ? withAgents : { ...withAgents, browser_control: switched }
  if (!isRecord(shellOptions)) return withBrowser
  const { backend: _backend, docker: _docker, ssh: _ssh, ...kept } = shellOptions
  return { ...withBrowser, shell_options: kept }
}

// A trusted project is not trusted with the sandbox, the programs, the limits or the environment the agents keep, and it
// cannot raise the network or add hosts: the user's own settings decide those. Its network can only be narrower, and it
// can turn the feature off but never on, so the user's `enabled: false` and `limits` always hold.
function projectBackgroundAgents(value: unknown): unknown {
  if (!isRecord(value)) return value
  const {
    enabled,
    sandbox: _sandbox,
    env_keep: _envKeep,
    keep_running: _keepRunning,
    programs: _programs,
    vm: _vm,
    allow_hosts: _allowHosts,
    limits: _limits,
    reserve_percent: _reservePercent,
    ...kept
  } = value
  if (kept.network === "full") delete kept.network
  if (kept.job_tools !== false) delete kept.job_tools
  if (kept.require_agent_sandbox !== true) delete kept.require_agent_sandbox
  return enabled === false ? { ...kept, enabled: false } : kept
}

/** Trust is decided for one folder: the repository, or the opened folder when there is none. */
export function trustRoot(directory: string, repository: string | undefined) {
  if (repository === undefined || path.dirname(repository) === repository) return directory
  return repository
}
