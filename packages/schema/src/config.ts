export * as Config from "./config.js"

import { Schema } from "effect"
import { ephemeral, inventory } from "./event.js"
import { Permission } from "./permission.js"
import { AbsolutePath, optional } from "./schema.js"
import { ConfigAgent } from "./config/agent.js"
import { ConfigBackgroundAgents } from "./config/background-agents.js"
import { ConfigMedia } from "./config/media.js"
import { ConfigCompaction } from "./config/compaction.js"
import { ConfigCommand } from "./config/command.js"
import { ConfigExperimental } from "./config/experimental.js"
import { ConfigFormatter } from "./config/formatter.js"
import { ConfigIdentity } from "./config/identity.js"
import { ConfigLSP } from "./config/lsp.js"
import { ConfigMCP } from "./config/mcp.js"
import { ConfigBrowser } from "./config/browser.js"
import { ConfigBrowserControl } from "./config/browser-control.js"
import { ConfigModel } from "./config/model.js"
import { ConfigPlugin } from "./config/plugin.js"
import { ConfigPolicy } from "./config/policy.js"
import { ConfigProvider } from "./config/provider.js"
import { ConfigReference } from "./config/reference.js"
import { ConfigSandbox } from "./config/sandbox.js"
import { ConfigBudget } from "./config/budget.js"
import { ConfigArchitect } from "./config/architect.js"
import { ConfigSubagents } from "./config/subagents.js"
import { ConfigCheckpoints } from "./config/checkpoints.js"
import { ConfigCodeGraph } from "./config/code-graph.js"
import { ConfigAudit } from "./config/audit.js"
import { ConfigBackgroundShell } from "./config/background-shell.js"
import { ConfigTriggers } from "./config/triggers.js"
import { ConfigGit } from "./config/git.js"
import { ConfigGoal } from "./config/goal.js"
import { ConfigLoop } from "./config/loop.js"
import { ConfigIndexing } from "./config/indexing.js"
import { ConfigMemory } from "./config/memory.js"
import { ConfigLearning } from "./config/learning.js"
import { ConfigRepoMap } from "./config/repo-map.js"
import { ConfigFallback } from "./config/fallback.js"
import { ConfigRedact } from "./config/redact.js"
import { ConfigShellOptions } from "./config/shell-options.js"
import { ConfigToolLimits } from "./config/tool-limits.js"
import { ConfigToolSearch } from "./config/tool-search.js"
import { ConfigHooks } from "./config/hooks.js"
import { ConfigWebhook } from "./config/webhook.js"
import { ConfigWebFetch } from "./config/webfetch.js"
import { ConfigDelegate } from "./config/delegate.js"
import { ConfigWebSearch } from "./config/websearch.js"
import { ConfigToolOutput } from "./config/tool-output.js"
import { ConfigWatcher } from "./config/watcher.js"
import { ConfigWarming } from "./config/warming.js"
import { ConfigWorktree } from "./config/worktree.js"

export class Info extends Schema.Class<Info>("Config.Info")({
  $schema: optional(Schema.String).annotate({
    description: "JSON schema reference for configuration validation",
  }),
  shell: Schema.String.pipe(optional).annotate({
    description: "Default shell to use for terminal and shell tool execution",
  }),
  model: ConfigModel.Selection.pipe(optional).annotate({
    description: "Default model to use when no session or agent model is selected",
  }),
  default_agent: Schema.String.pipe(optional).annotate({
    description: "Default primary agent to use when no session agent is selected",
  }),
  update: Schema.Literals(["disable", "notify", "auto"]).pipe(optional).annotate({
    description: "Disable updates, notify when one is available, or install updates automatically",
  }),
  share: Schema.Literals(["manual", "auto", "disabled"]).pipe(optional).annotate({
    description: "Control whether sessions may be shared manually, automatically, or not at all",
  }),
  enterprise: Schema.Struct({
    url: Schema.String.pipe(optional),
  })
    .pipe(optional)
    .annotate({
      description: "Enterprise sharing service configuration",
    }),
  username: Schema.String.pipe(optional).annotate({
    description: "Username displayed in conversations and used for telemetry identity",
  }),
  timezone: Schema.String.pipe(optional).annotate({
    description: "IANA time zone for schedules, e.g. America/Los_Angeles. Defaults to the server's local zone",
  }),
  automations: Schema.Boolean.pipe(optional).annotate({
    description:
      "Run prompts, shell commands or Code Mode actions on a timer, on a cron schedule, or on push events from connected MCP servers. Defaults to true; set false to disable.",
  }),
  permissions: Permission.Ruleset.pipe(optional).annotate({
    description: "Ordered tool permission rules applied to agent tool use",
  }),
  policies: ConfigPolicy.Info.pipe(Schema.Array, optional).annotate({
    description: "Ordered policies controlling access to providers, tools, and integrations",
  }),
  agents: Schema.Record(Schema.String, ConfigAgent.Info).pipe(optional).annotate({
    description: "Named built-in agent overrides and custom agent definitions",
  }),
  snapshots: Schema.Boolean.pipe(optional).annotate({
    description: "Enable snapshots used for undo and revert behavior",
  }),
  steer: Schema.Boolean.pipe(optional).annotate({
    description:
      "Minimal interface only: send a message typed while the agent works right away, so it joins the running turn, instead of queuing it until the turn ends. Defaults to false; the full-screen UI and the HTTP API have their own message_mode.",
  }),
  watcher: ConfigWatcher.Info.pipe(optional).annotate({
    description: "Filesystem watcher configuration",
  }),
  formatter: ConfigFormatter.Info.pipe(optional).annotate({
    description: "Enable built-in formatters or configure formatter overrides",
  }),
  lsp: ConfigLSP.Info.pipe(optional).annotate({
    description: "Enable built-in language servers or configure server overrides",
  }),
  media: ConfigMedia.Info.pipe(optional).annotate({
    description: "Media processing configuration",
  }),
  tool_output: ConfigToolOutput.Info.pipe(optional).annotate({
    description: "Tool output truncation thresholds",
  }),
  mcp: ConfigMCP.Info.pipe(optional).annotate({
    description: "MCP server configuration",
  }),
  browser: ConfigBrowser.Info.pipe(optional).annotate({
    description: "Browser automation through the Playwright MCP server",
  }),
  browser_control: ConfigBrowserControl.Info.pipe(optional).annotate({
    description: "Browser control for the agent on the user's machine",
  }),
  compaction: ConfigCompaction.Info.pipe(optional).annotate({
    description: "Conversation compaction behavior",
  }),
  skills: Schema.String.pipe(Schema.Array, optional).annotate({
    description: "Additional paths or URLs to discover skills from",
  }),
  commands: Schema.Record(Schema.String, ConfigCommand.Info).pipe(optional).annotate({
    description: "Named slash command definitions",
  }),
  instructions: Schema.String.pipe(Schema.Array, optional).annotate({
    description: "Additional paths or URLs supplying ambient instructions",
  }),
  references: ConfigReference.Info.pipe(optional).annotate({
    description: "Named local directories or Git repositories available as external context",
  }),
  delegate: ConfigDelegate.Info.pipe(optional).annotate({
    description: "Delegate tasks to external coding agents over ACP (off by default). Agents come from the user's own config.",
  }),
  hooks: ConfigHooks.Info.pipe(optional).annotate({
    description: "Shell-command and HTTP hooks run at fixed points in the agent's work (Claude Code compatible)",
  }),
  webhooks: Schema.Array(ConfigWebhook.Info).pipe(optional).annotate({
    description: "Signed JSON POSTs to your endpoints when a turn finishes or fails, or a permission or question is asked",
  }),
  webfetch: ConfigWebFetch.Info.pipe(optional).annotate({
    description: "Web fetch settings, including whether private network addresses may be reached",
  }),
  budget: ConfigBudget.Info.pipe(optional).annotate({
    description: "Spending limits per session, day and month, in dollars and tokens. A project can only tighten them.",
  }),
  sandbox: ConfigSandbox.Info.pipe(optional).annotate({
    description: "OS sandbox for shell commands. Project config may only tighten it.",
  }),
  shell_options: ConfigShellOptions.Info.pipe(optional).annotate({
    description: "Where shell commands run (local, docker or ssh) and whether they stop when YukiOshi exits",
  }),
  tool_limits: ConfigToolLimits.Info.pipe(optional).annotate({
    description: "A note when the model repeats an identical tool call, and optional time limits per tool",
  }),
  tool_search: ConfigToolSearch.Info.pipe(optional).annotate({
    description: "How MCP tools reach the model: by name only, found with search in Code Mode, when they are many (auto), always, or never",
  }),
  plugin_autoupdate: Schema.Boolean.pipe(optional).annotate({
    description:
      "Install newer versions of plugins that follow a range or @latest on their own at start. Off by default: a newer version is only reported until you update. Read from the user's global config only; a project cannot turn it on.",
  }),
  memory: ConfigMemory.Info.pipe(optional).annotate({
    description: "Explicit cross-session project memory (memory_recall and memory_save tools)",
  }),
  learning: ConfigLearning.Info.pipe(optional).annotate({
    description: "Learned skills (skill_save) and learning nudges. Learned skills are read from the global config only.",
  }),
  repo_map: ConfigRepoMap.Info.pipe(optional).annotate({
    description: "Compact repository map in the system context (global config only)",
  }),
  fallback: ConfigFallback.Info.pipe(optional).annotate({
    description: "Switch to another model when the provider fails, and rotate provider API keys",
  }),
  code_graph: ConfigCodeGraph.Info.pipe(optional).annotate({
    description: "Repository structure signals (code_graph tool), not ground truth",
  }),
  indexing: ConfigIndexing.Info.pipe(optional).annotate({
    description: "Semantic code search configuration (code_search tool)",
  }),
  goal: ConfigGoal.Info.pipe(optional).annotate({
    description: "Standing goals (/goal) that YukiOshi keeps working on across turns until they are met",
  }),
  loop: ConfigLoop.Info.pipe(optional).annotate({
    description: "Repeating prompts (/loop) on an interval, with a run limit and a minimum interval",
  }),
  architect: ConfigArchitect.Info.pipe(optional).annotate({
    description: "Architect/editor two-model mode (off by default)",
  }),
  background_agents: ConfigBackgroundAgents.Info.pipe(optional).annotate({
    description: "Background coding agents: start, message and stop other agents in the background. Projects can only turn them off.",
  }),
  subagents: ConfigSubagents.Info.pipe(optional).annotate({
    description: "Subagent options: background, parallel (task_parallel) and fork. All off by default",
  }),
  checkpoints: ConfigCheckpoints.Info.pipe(optional).annotate({
    description: "Durable git checkpoints on a separate YukiOshi ref (off by default)",
  }),
  git: ConfigGit.Info.pipe(optional).annotate({
    description: "Git behaviour: auto_commit commits each completed turn (off by default)",
  }),
  agent_sources: Schema.Array(Schema.Literal("claude")).pipe(optional).annotate({
    description:
      'Extra agent folders to read: ["claude"] also loads agents/*.md from ~/.claude and from the project .claude folders. Off by default; global config only, so a project cannot switch it on.',
  }),
  audit: ConfigAudit.Info.pipe(optional).annotate({
    description: "Local audit log of tool calls and permission prompts (off by default; global config only)",
  }),
  background_shell: ConfigBackgroundShell.Info.pipe(optional).annotate({
    description:
      "The monitor, job_list and job_stop tools for background shell commands, and their limits: max_jobs, max_minutes, run_wait_seconds (off by default; global config only in an untrusted project)",
  }),
  triggers: ConfigTriggers.Info.pipe(optional).annotate({
    description: "Unattended runs started by POST /trigger (off by default; global config only)",
  }),
  redact: ConfigRedact.Info.pipe(optional).annotate({
    description: "Masking of secrets in log lines and the audit log (on by default; global config only)",
  }),
  websearch: ConfigWebSearch.Selection.pipe(optional).annotate({
    description: "Web search provider selection",
  }),
  plugins: ConfigPlugin.Plugins.pipe(optional).annotate({
    description: "Ordered plugin enablement directives and external package declarations",
  }),
  worktree: ConfigWorktree.Info.pipe(optional).annotate({
    description: "Directory defaults for local worktree creation",
  }),
  warming: ConfigWarming.Warming.pipe(optional).annotate({
    description: "Keep recently active sessions warm with transient model requests (default: false)",
  }),
  providers: Schema.Record(Schema.String, ConfigProvider.Info).pipe(optional),
  identities: Schema.Record(Schema.String, ConfigIdentity.Info).pipe(optional).annotate({
    description:
      "Named ways to get a token from a company identity provider, which providers and remote MCP servers name in `identity`.",
  }),
  experimental: ConfigExperimental.Info.pipe(optional),
}) {}

const AgentPatch = Schema.Struct({
  model: Schema.NullOr(ConfigModel.Short).pipe(optional),
})

export const Patch = Schema.Struct({
  shell: Schema.NullOr(Schema.String).pipe(optional),
  agents: Schema.Record(Schema.NonEmptyString, AgentPatch).pipe(optional),
  experimental: Schema.Struct({
    mcp_apps: Schema.NullOr(Schema.Boolean).pipe(optional),
  }).pipe(optional),
  learning: Schema.Struct({
    nudges: Schema.NullOr(Schema.Boolean).pipe(optional),
  }).pipe(optional),
}).annotate({ identifier: "Config.Patch" })
export interface Patch extends Schema.Schema.Type<typeof Patch> {}

export class Document extends Schema.Class<Document>("Config.Document")({
  type: Schema.Literal("document"),
  path: AbsolutePath.pipe(optional),
  info: Info,
}) {}

export class Directory extends Schema.Class<Directory>("Config.Directory")({
  type: Schema.Literal("directory"),
  path: AbsolutePath,
  untrusted: Schema.Boolean.pipe(optional).annotate({
    description: "A folder of a project that is not trusted: its plugins and shell commands stay off",
  }),
}) {}

export const Entry = Schema.Union([Document, Directory]).annotate({
  identifier: "Config.Entry",
})
export type Entry = typeof Entry.Type

const Updated = ephemeral({
  type: "config.updated",
  schema: {},
})

export const Event = { Updated, Definitions: inventory(Updated) }
