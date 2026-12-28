export * as ConfigAgentPlugin from "./agent.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Document, Info, type Entry } from "@yukioshi/schema/config"
import { ConfigAgent } from "@yukioshi/schema/config/agent"
import path from "path"
import { Effect } from "effect"
import { Agent } from "../../agent.js"
import { Config } from "../../config.js"
import { ConfigMarkdown } from "../markdown.js"
import { ConfigUntrusted } from "../untrusted.js"
import { ConfigEntryObserver } from "./entry-observer.js"
import { ConfigAgentDefinition } from "../agent-definition.js"
import { ConfigSessionAgents } from "../session-agents.js"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { Permission } from "../../permission.js"
import type { FileAccess } from "../../file-access.js"
import type { ReadTool } from "../../tool/plugin/read.js"
import type { EditTool } from "../../tool/plugin/edit.js"
import { AbsolutePath } from "../../schema.js"

const legacySources = [
  { pattern: "{agent,agents}/**/*.md", primary: false },
  { pattern: "{mode,modes}/*.md", primary: true },
] as const
// Keep in sync with the legacySources patterns and the name-strip regex in decode.
const sourceDirectories = ["agent", "agents", "mode", "modes"] as const
const ownsName = new Set(["goal", "reasoning", "research", "auto"])
type PathAction = FileAccess.ExternalDirectoryAuthorization["action"] | typeof ReadTool.name | typeof EditTool.name

export const Plugin = define({
  id: "opencode.config.agent",
  effect: Effect.fn(function* (ctx) {
    const config = yield* Config.Service
    const fs = yield* FSUtil.Service
    const global = yield* Global.Service
    const loadEntry = Effect.fnUntraced(function* (entry: Entry, claude: boolean) {
      if (entry.type === "document") return [entry]
      if (entry.type !== "directory") return []
      const isClaude = path.basename(entry.path) === ".claude"
      // Claude's agent folders (~/.claude and project .claude) are read only when the global config sets
      // agent_sources: ["claude"]. A project file cannot set it (projectAlways drops it).
      if (isClaude && !claude) return []
      // A Claude `.claude` folder holds agents only: its modes are not read.
      const files = yield* discover(fs, entry.path, isClaude)
      return yield* Effect.forEach(files, (file) =>
        fs.readFileStringSafe(file.filepath).pipe(
          Effect.flatMap((content) => (content ? decode(file, content) : Effect.succeed(undefined))),
          Effect.orElseSucceed(() => undefined),
        ),
      ).pipe(
        Effect.map((documents) => documents.filter((document): document is Document => document !== undefined)),
        Effect.map((documents) => (entry.untrusted ? documents.map(restrictAgents) : documents)),
      )
    })
    const load = Effect.fn("ConfigAgentPlugin.load")(function* () {
      const entries = yield* config.entries()
      const claude = Config.latest(entries, "agent_sources")?.includes("claude") === true
      const documents = yield* Effect.forEach(entries, (entry) => loadEntry(entry, claude)).pipe(
        Effect.map((documents) => documents.flat()),
      )
      // `run --agents` agents are session-only and merge last, like the run's own command line.
      return [...documents, ...sessionDocuments()]
    })
    const loaded = yield* ConfigEntryObserver.observeSources({
      config,
      event: ctx.event,
      directories: sourceDirectories,
      load,
      reload: ctx.agent.reload(),
    })
    yield* ctx.agent.transform((editor) => {
      const permissions = loaded.documents.flatMap((document) => document.info.permissions ?? [])
      const add = (target: Permission.Rule[], rules: Permission.Ruleset) =>
        ConfigUntrusted.addRules(target, rules, (rule) => expandPermission(rule, global.home))
      const configuredDefault = Config.latest(loaded.documents, "default_agent")
      if (configuredDefault !== undefined) editor.default(Agent.ID.make(configuredDefault))
      for (const current of editor.list()) {
        editor.update(current.id, (agent) => add(agent.permissions, permissions))
      }

      // As in the fork: a user's own agent with a prompt that shares a name with one of the newer built-in modes
      // replaces the mode. An untrusted project cannot do this, so it never makes a read-only mode writable.
      const replaced = new Set(
        loaded.documents
          .flatMap((document) => Object.entries(document.info.agents ?? {}))
          .filter(([id, item]) => ownsName.has(id) && item.system !== undefined && !ConfigUntrusted.fromUntrusted(item))
          .map(([id]) => Agent.ID.make(id)),
      )
      for (const id of replaced) {
        editor.remove(id)
        editor.update(id, (agent) => {
          agent.mode = "all"
          add(agent.permissions, permissions)
        })
      }

      for (const document of loaded.documents) {
        for (const [id, item] of Object.entries(document.info.agents ?? {})) {
          const agentID = Agent.ID.make(id)
          if (item.disabled) {
            editor.remove(agentID)
            continue
          }

          const exists = editor.get(agentID) !== undefined
          editor.update(agentID, (agent) => {
            if (!exists) add(agent.permissions, permissions)
            if (item.model !== undefined)
              agent.model = {
                id: item.model.model,
                providerID: item.model.providerID,
                ...(item.model.variant === undefined ? {} : { variant: item.model.variant }),
              }
            if (item.request !== undefined) {
              Object.assign(agent.request.headers, item.request.headers ?? {})
              Object.assign(agent.request.body, item.request.body ?? {})
            }
            if (item.system !== undefined) agent.system = item.system
            if (item.description !== undefined) agent.description = item.description
            if (item.mode !== undefined) agent.mode = item.mode
            if (item.hidden !== undefined) agent.hidden = item.hidden
            if (item.color !== undefined) agent.color = item.color
            if (item.steps !== undefined) agent.steps = item.steps
            if (item.memory !== undefined) agent.memory = item.memory
            if (item.skills !== undefined) agent.skills = [...item.skills]
            if (item.hooks !== undefined) agent.hooks = structuredClone(item.hooks) as typeof agent.hooks
            if (item.permissions !== undefined) {
              add(agent.permissions, item.permissions)
            }
          })
        }
      }
    })
  }),
})

/** An untrusted project's agent file may describe an agent, but not authorize anything or add to its requests. */
function restrictAgents(document: Document) {
  const agents = Object.entries(document.info.agents ?? {}).map(
    ([name, agent]) => [name, ConfigAgent.Info.make(ConfigUntrusted.agent({ ...agent }) ?? {})] as const,
  )
  const info = Info.make({ agents: Object.fromEntries(agents) })
  ConfigUntrusted.markQuestions(info)
  return new Document({ ...document, info })
}

function expandPermission(rule: Permission.Rule, home: string): Permission.Rule {
  // Expand only resources tools resolve as filesystem paths. Bash resources are raw shell text:
  // rewriting `$HOME/private/**` would miss `$HOME/private/key`, and safe expansion needs shell-aware parsing.
  return isPathAction(rule.action) ? { ...rule, resource: expandHome(rule.resource, home) } : rule
}

function isPathAction(action: string): action is PathAction {
  return (Permission.pathActions satisfies readonly PathAction[]).some((item) => item === action)
}

function expandHome(resource: string, home: string) {
  if (resource === "~" || resource === "$HOME") return home
  const relative = resource.startsWith("~/")
    ? resource.slice(2)
    : resource.startsWith("$HOME/") || resource.startsWith("$HOME\\")
      ? resource.slice(6)
      : undefined
  if (relative !== undefined) return (path.posix.isAbsolute(home) ? path.posix : path.win32).join(home, relative)
  return resource
}

function discover(fs: FSUtil.Interface, directory: string, claude = false) {
  return Effect.forEach(claude ? legacySources.slice(0, 1) : legacySources, (source) =>
    fs
      .scan(source.pattern, { cwd: directory, absolute: true, dot: true, symlink: true, ignore: FSUtil.ignoreGlobs })
      .pipe(
        Effect.map((files) => files.toSorted().map((filepath) => ({ directory, filepath, primary: source.primary }))),
      ),
  ).pipe(
    Effect.map((files) => files.flat()),
    Effect.orElseSucceed(() => []),
  )
}

/** Agents from `YUKIOSHI_SESSION_AGENTS` (set by `run --agents`). A bad entry is skipped with a warning. */
function sessionDocuments(): Document[] {
  const raw = process.env.YUKIOSHI_SESSION_AGENTS
  if (!raw) return []
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    console.warn("[config] YUKIOSHI_SESSION_AGENTS is not valid JSON; no session agents were loaded")
    return []
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return []
  const agents: Record<string, ConfigAgent.Info> = {}
  for (const { name, outcome } of ConfigSessionAgents.sessionAgentOutcomes(parsed as Record<string, unknown>)) {
    if (outcome._tag === "Rejected") {
      console.warn(`[config] --agents: agent "${name}" skipped: ${outcome.reason}`)
      continue
    }
    for (const note of outcome.notes) console.warn(`[config] --agents ${name}: ${note}`)
    agents[name] = outcome.agent
  }
  return Object.keys(agents).length ? [new Document({ type: "document", info: Info.make({ agents }) })] : []
}

const decode = Effect.fnUntraced(function* (
  file: { directory: string; filepath: string; primary: boolean },
  content: string,
) {
  const markdown = ConfigMarkdown.parseOption(content)
  if (!markdown) {
    yield* Effect.logWarning("agent file skipped", { filepath: file.filepath, reason: "markdown" })
    return
  }
  const name =
    typeof markdown.data.name === "string"
      ? markdown.data.name
      : path
          .relative(file.directory, file.filepath)
          .replaceAll("\\", "/")
          .replace(/^(agent|agents|mode|modes)\//, "")
          .replace(/\.md$/, "")
  const outcome = ConfigAgentDefinition.fromFields({
    name,
    data: markdown.data,
    body: markdown.content.trim(),
    claude: path.basename(file.directory) === ".claude",
  })
  if (outcome._tag === "Rejected") {
    yield* Effect.logWarning("agent file skipped", { filepath: file.filepath, reason: "frontmatter", issue: outcome.reason })
    return
  }
  for (const note of outcome.notes) yield* Effect.logWarning("agent file note", { filepath: file.filepath, note })
  const agent = outcome.agent
  const info = Info.make({
    agents: { [name]: file.primary ? ConfigAgent.Info.make({ ...agent, mode: "primary" }) : agent },
  })
  return new Document({ type: "document", path: AbsolutePath.make(file.filepath), info })
})
