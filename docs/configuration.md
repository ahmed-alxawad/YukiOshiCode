# Configuration

YukiOshi reads JSON or JSONC (JSON with comments) from a few places and merges
them. Run `yukioshi debug config` to see the result for the current folder.

## Files and precedence

Later sources override earlier ones:

1. **Global**: `~/.config/yukioshi/yukioshi.json` (or `.jsonc`)
2. **`YUKIOSHI_CONFIG`**: a config file named by this variable
3. **Project**: `yukioshi.json` in the current folder and each parent folder up
   to the repository root
4. **Project folders**: `.yukioshi/` in the project, plus `YUKIOSHI_CONFIG_DIR`
   if set
5. **`YUKIOSHI_CONFIG_CONTENT`**: inline JSON in this variable
6. **Managed**: system-wide settings an administrator puts in
   `/etc/yukioshi` (Linux), `/Library/Application Support/yukioshi` (macOS), or
   `C:\ProgramData\yukioshi` (Windows, on the drive Windows runs from), and macOS managed preferences deployed
   through MDM. These override everything else.

Older `opencode.json` files and `.opencode/` folders are still read; when both
names exist in the same place, the YukiOshi file wins. Set
`YUKIOSHI_DISABLE_PROJECT_CONFIG=1` to ignore project files entirely.

A `.yukioshi/` folder can also hold:

| Folder                 | Contains                                     |
| ---------------------- | -------------------------------------------- |
| `agent/` or `agents/`  | custom agents, one Markdown file each        |
| `command/` or `commands/` | custom slash commands                     |
| `skill/` or `skills/`  | skills (see [Skills](skills.md))             |
| `plugin/` or `plugins/` | plugins (run only in trusted repositories)  |

Settings for the terminal UI itself (theme, keybindings) live in a separate
`cli.json` next to `yukioshi.json`. See [Appearance](appearance.md).

## Variables

String values can pull in environment variables and files when the config is
read:

```jsonc
{
  "provider": { "openai": { "options": { "apiKey": "{env:OPENAI_API_KEY}" } } },
  "instructions": ["{file:./docs/agent-rules.md}"]
}
```

Keep API keys out of checked-in config files: use `{env:…}` or
`yukioshi providers login`, which stores them in your OS keychain.

### Local MCP environment

Local stdio MCP servers run in an isolated environment to prevent ambient credentials and API keys from leaking to child processes. By default, they do not inherit the parent process's environment variables, receiving only essential system variables: `PATH`, `HOME`, `USER`, `LANG`, `LC_*`, `TERM`, `TMPDIR`, `SHELL`, and standard proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, etc.). On Windows they also inherit `SystemRoot`, `PATHEXT`, `COMSPEC`, `USERPROFILE`, and `APPDATA`.

Pass any required environment variables explicitly with `environment` (or its `env` alias):

```jsonc
{
  "mcp": {
    "private-service": {
      "type": "local",
      "command": ["npx", "-y", "@example/private-mcp"],
      "environment": { "PRIVATE_SERVICE_TOKEN": "{env:PRIVATE_SERVICE_TOKEN}" }
    }
  }
}
```

Normal `{env:…}` substitution applies to both aliases. If a local MCP server strictly requires the full parent environment, including all parent credentials and variables, set `"inherit_env": true` on that server's entry.

## Common settings

```jsonc
{
  // The model for the main agent, and a cheaper one for small jobs like titles
  "model": "anthropic/claude-sonnet-4-5",
  "small_model": "anthropic/claude-haiku-4-5",

  // Extra instruction files added to every session
  "instructions": ["CONTRIBUTING.md"],

  // What the agent may do without asking (see Permissions and safety)
  "permission": { "edit": "ask", "bash": { "*": "ask", "npm test": "allow" } },

  // MCP servers
  "mcp": {
    "docs": { "type": "remote", "url": "https://example.com/mcp" },
    "files": { "type": "local", "command": ["npx", "-y", "@example/mcp-files"] }
  },

  // Optional features, off by default (see Features); the sandbox is on by default on Linux and macOS
  "memory": { "enabled": true },
  // Already on by default where it works. Set "enabled": true only to refuse
  // commands when the sandbox cannot start.
  "sandbox": { "enabled": true },

  // Optional dollar and token limits; omitted means unlimited
  "budget": { "daily": 10, "monthly": 100, "tokens": { "session": 500000 } },

  // Optional outgoing notifications; omitted means disabled
  "webhooks": [{
    "url": "https://example.test/yukioshi",
    "events": ["turn.finished", "turn.failed"],
    "secret": "{env:YUKIOSHI_WEBHOOK_SECRET}"
  }],

  // Optional authenticated trigger on yukioshi serve (global only, off by default)
  "triggers": {
    "enabled": true,
    "token_env": "YUKIOSHI_TRIGGER_TOKEN",
    "directories": ["/home/user/projects/my-repo"],
    "mode": "review" // "review" (default) or "plan"
  },

  "autoupdate": "notify"
}
```

| Key                    | Purpose                                                             | Guide                                       |
| ---------------------- | ------------------------------------------------------------------- | ------------------------------------------- |
| `model`, `small_model` | default models, as `provider/model`                                 | [Providers](providers.md)                   |
| `provider`             | provider options, custom endpoints, extra models                    | [Providers](providers.md)                   |
| `enabled_providers`, `disabled_providers` | limit which providers load                       | [Providers](providers.md)                   |
| `permission`           | per-tool rules: `allow`, `ask`, or `deny`                           | [Permissions and safety](permissions-and-safety.md) |
| `shell`                | default shell path, as a string                                    | [Features](features.md#shell-process-lifecycle) |
| `shell_options`        | `backend`: where shell commands run: `local` (default), `docker` (`docker.image`, `docker.network`, `docker.mount`) or `ssh` (`ssh.host`, `ssh.user`, `ssh.port`, `ssh.identity_file`); global config only. `kill_on_exit`: stop shell children when YukiOshi exits. The 0.4.2 `shell` object still works | [Features](features.md#shell-backends-docker-and-ssh) |
| `sandbox`              | OS sandbox for shell commands and file edits                        | [Permissions and safety](permissions-and-safety.md) |
| `redact`               | mask secrets before sending to model: `enabled` (default true), `patterns`, `allow` | [Permissions and safety](permissions-and-safety.md#secret-redaction) |
| `hooks`                | your commands at fixed points in the agent's work                   | [Hooks](hooks.md)                           |
| `skills`               | extra skill folders (`paths`), skill indexes (`urls`), and skills YukiOshi writes itself (`learn`, off by default) | [Skills](skills.md)                         |
| `memory`, `indexing`, `code_graph` | optional features (`memory.max_chars` caps memory, default 4000) | [Features](features.md)                     |
| `mcp`                  | MCP servers (`local` command or `remote` `http`/`https` URL)        | [MCP servers](permissions-and-safety.md#mcp-servers) |
| `agent`                | custom agents and per-agent models, prompts, and permissions        |                                             |
| `instructions`         | extra instruction files; `.yukioshi/rules/*.md` (and `rules/*.md` in your config folder) load when a read file matches the `paths` in their front matter | |
| `lsp`, `formatter`     | language servers (off unless `lsp` is `true` or an object) and formatters |                                             |
| `experimental.lsp_tool` | the `lsp` code navigation tool when language servers are on (off by default). `YUKIOSHI_FLAGS=lsp_tool` also turns it on; the 0.4.2 top-level `lsp_tool` still works | [Features](features.md#code-navigation) |
| `websearch`            | the `websearch` tool, off until a provider is set: `provider` (`exa`, `parallel` or `random`). The 0.4.2 name `web_search` with `enabled` still works | [Features](features.md#web-search) |
| `learning`             | learning nudges: `nudges` (off by default; global only), `min_tool_calls` (8), `every_turns` (20) | [Learning nudges](features.md#learning-nudges) |
| `repo_map`             | repo map in the system context: `enabled` (off by default; global only), `tokens` (1024) | [Repo map](features.md#repo-map) |
| `webfetch`             | webfetch options: `allow_private` (off by default; global only) | [Permissions and safety](permissions-and-safety.md#webfetch-and-private-network-protection) |
| `compaction`           | how long conversations are summarised to stay within context        |                                             |
| `goal`                 | `/goal` (on by default): `enabled` and `max_rounds` (default 20)                    | [Features](features.md)                     |
| `loop`                 | `/loop` (on by default): `enabled`, `max_runs` (50), `min_interval` seconds (60) | [Features](features.md#loop) |
| `fallback`             | backup `models` and API-key rotation when a provider fails (off by default) | [Providers](providers.md#fallback-models-and-key-rotation) |
| `tool_limits`          | repeated-call note (`repeat_nudge`) and per-tool time limits (`timeout`) | [Tool limits](#tool-limits)                 |
| `tool_search`          | load MCP tool schemas on demand (`auto`, `true`, `false`) and size threshold | [MCP tool search](#mcp-tool-search) |
| `webhooks`             | optional outgoing notifications for turns, permission asks, and questions | [Webhooks](#webhooks) |
| `budget`               | optional dollar/token limits for a session, day, or month | [Spending limits](#spending-limits) |
| `delegate`             | hand tasks to other coding agents over ACP: `enabled`, `agents`, per-agent `timeout` and `handshakeTimeout` (default 60000 ms) (off by default) | [Features](features.md#delegating-to-other-agents) |
| `browser`              | browser automation via Playwright MCP, using an installed Brave, Chrome, Chromium or Edge: `enabled` (off by default), `headless` (default true), `engine` (`brave`, `chrome`, `chromium`, `msedge`; default: first installed), `executable` (program path), `allow_private` (default false) | [Features](features.md#browser-automation) |
| `checkpoints`          | durable git commits on `refs/yukioshi/checkpoints/*` (off by default) | [Features](features.md#git-checkpoints) |
| `git`                  | `auto_commit`: commit each completed turn's changes (off by default); `/undo` reverts them | [Features](features.md#undo-and-auto-commit) |
| `audit`                | local log of tool calls and approvals: `enabled` (off by default; global config only) | [Permissions and safety](permissions-and-safety.md#audit-log) |
| `subagents`            | background subagents (`background`), the `task_parallel` tool (`parallel`), and `task` with `fork: true` that inherits a copy of the parent conversation (`fork`), all off by default | [Features](features.md#subagents) |
| `background_shell`     | shell commands in the background with `monitor`, `job_list` and `job_stop`: `enabled` (off by default), `max_jobs` (4), `max_minutes` (30), `run_wait_seconds` (60) | [Features](features.md#background-shell-commands) |
| `background_agents`    | jobs of other coding agents (Claude Code, Codex, Antigravity, OpenCode) started in the background: `enabled` (on by default), `reserve_percent` (10), `keep_running`, `sandbox` (on), `vm` (`engine` off/docker/podman, off by default), `limits` (`max_running` 8, `minutes` 60, `turns` 50, `cost_usd` none), `network` (`off`, `service` (default), `full`), `allow_hosts`, `programs`, `env_keep`, `job_tools`. A project can only turn them off or narrow the network | [Background agents](agents.md) |
| `usage_monitor`        | live usage limits of the agents (5-hour, weekly, per model) in the sidebar and `/usage`: `enabled` (on by default; off with background agents off) | [Background agents](agents.md#usage-limits) |
| `agent_checkins`       | timer notes on screen while an agent job works: `enabled` (off by default), `every_minutes` (10); the note never goes to the model | [Background agents](agents.md) |
| `share`, `enterprise.url` | session sharing (`manual`, `auto`, `disabled`) and the share server it needs | [Features](features.md) |
| `triggers`             | authenticated HTTP trigger endpoint on `yukioshi serve` (global only) | [Features](features.md#triggers) |
| `default_agent`        | the primary agent used when none is chosen (default `build`)       |                                             |
| `architect`            | architect/editor mode — a read-only planner writes an edit plan, an editor subagent applies it: `enabled` (off by default), `planner_model`, `editor_model` | [Features](features.md#architecteditor-mode) |
| `agent_sources`        | extra read-only subagent sources, e.g. `["claude"]` to also read `~/.claude/agents` and project `.claude/agents` (global config only; default none) | [Features](features.md#session-agents-and-claude-agent-folders) |
| `subagent_depth`       | how deep subagents may nest (default 1: no subagents of subagents) | [Features](features.md#subagents)           |
| `snapshot`             | file snapshots for undo (default true)                             |                                             |
| `autoupdate`           | daily background updates: not set or `true` installs newer minor and patch releases of script installs (other installs, major and pre-releases are only announced), `"notify"` only notifies, `false` never checks (global config only) | [Installation](installation.md#automatic-updates) |
| `steer`                | the minimal interface (`--mini`) sends a message typed during a turn into that turn instead of its queue (off by default; the terminal UI and the HTTP API always do) | [Features](features.md#sending-a-message-while-the-agent-works) |
| `message_mode` (`cli.json`) | what Enter does in the terminal UI while the agent works: `"queue"` (default) holds the message until the turn ends, `"steer"` sends it at once; the command palette toggle overrides it. `steer` above is the same choice for `--mini` | [Features](features.md#sending-a-message-while-the-agent-works) |

In a repository you have not trusted, `hooks`, `plugin`, `delegate`, `webhooks`,
`browser`, `architect` (when enabled), `shell`, local MCP servers, `lsp` and `formatter` entries with their own command, and
custom provider endpoints (`api`, `options.baseURL`, `options.headers`, credentials)
as well as project-only providers (e.g. Ollama, vLLM, LM Studio) are ignored
until you run `yukioshi trust .`. See
[Permissions and safety](permissions-and-safety.md#repository-trust).

## Claude Agent provider

The Claude Agent provider works through Anthropic's Claude Agent SDK. That package is Anthropic's own and not open
source, so it is not included in YukiOshi Code. YukiOshi offers to download it when you connect
Claude in `/connect`. You can also add it yourself into the data folder (`~/.local/share/yukioshi` on Linux; the
provider's message names the exact command and folder):

```sh
npm install --prefix ~/.local/share/yukioshi/claude-agent-sdk @anthropic-ai/claude-agent-sdk@0.3.301
```

Everything else works without it.

## Spending limits

Spending limits are off unless `budget` is configured. Set `session`, `daily`,
or `monthly` in US dollars, or use the matching `tokens` limits for providers
without reliable prices. Limits include subagent usage and all projects stored
in the same YukiOshi data store. At 80% YukiOshi warns once per session; at the
limit it stops before the next model request and explains how to raise the
limit. `yukioshi run` exits with status 6 when a limit stops the turn (see
[exit codes](commands.md#exit-codes)).

```jsonc
{
  "budget": {
    "session": 2,
    "daily": 10,
    "monthly": 100,
    "tokens": { "session": 200000 }
  }
}
```

## Webhooks

Webhooks are off unless `webhooks` is configured. Each matching event sends a
small JSON notification for `turn.finished`, `turn.failed`, `permission.asked`,
or `question.asked`. Notifications never include prompts, message text, file
contents, tool output, or environment values. `permission.asked` names what is
being asked for (such as the command), with secrets masked and each entry cut
to 300 characters. A webhook can set `headers` and an `events` subset; omitted
`events` means all four events. A webhook may point at any address, including
one on your own network, because only your own config (or a repository you
trust) can define one.

When `secret` is set, YukiOshi sends `X-YukiOshi-Signature: sha256=<hex>`.
Verify the raw request body before parsing it:

```ts
const expected = "sha256=" + createHmac("sha256", secret).update(rawBody).digest("hex")
const a = Buffer.from(signature ?? "")
const b = Buffer.from(expected)
// timingSafeEqual throws on different lengths, so compare lengths first.
if (a.length === b.length && timingSafeEqual(a, b)) accept()
```

Delivery has a 10-second timeout and retries network errors and 5xx responses
twice. 4xx responses are not retried, and delivery never delays the agent. For
that reason `yukioshi run` does not wait for retries: it exits when the turn
ends, so a retry still pending then is dropped. `yukioshi serve` and the
terminal UI keep retrying.

## Tool limits

When the model calls the same tool with the same input three times in one turn
and gets the same result each time, YukiOshi adds a note to that result telling
it to use what it already has or change approach. From the fifth time the note
is firmer. A call whose result changed (tests re-run after an edit) never
counts. Turn the note off with `"repeat_nudge": false`.

Tools have no time limit of their own by default. `timeout` (milliseconds)
stops a tool call that runs too long; the model is told it was stopped and the
turn continues:

```json
{
  "tool_limits": {
    "timeout": { "*": 120000, "webfetch": 30000, "my-mcp-server_query": 60000 }
  }
}
```

MCP tools are named `<server>_<tool>`. A tool that reports progress is stopped after 30 minutes whatever its limit (see [MCP servers](permissions-and-safety.md#mcp-servers)). A single number applies to every tool. `"*"` covers every tool not named, except
`bash` (it has its own `timeout`), `task`, `task_parallel`, `question`, and
`plan_exit`, which wait on a command, a subagent, or you; name one of them to
limit it anyway. `0` turns a limit off. Built-in operations (git commands, ripgrep search, formatters, HTTP fetches, and upgrades) have their own safeguards; see [Built-in operation timeouts](permissions-and-safety.md#built-in-operation-timeouts).

## MCP tool search

When you configure MCP servers with many tools, sending all tool schemas on every request can consume tens of kilobytes of context. Tool search defers loading MCP tool definitions until the model searches or selects them.

By default (`"enabled": "auto"`), tool search turns on when total MCP tool definitions exceed 20,000 characters. You can force it on (`true`), turn it off (`false`), or adjust the threshold:

```json
{
  "tool_search": {
    "enabled": "auto",
    "threshold": 20000
  }
}
```

When search mode is active, the model receives a `tool_search` tool listing available deferred tool names and brief summaries. When the model searches or selects a tool (`select:tool_name`), the tool's full definition is loaded for all subsequent steps in the session.

## Webfetch

The `webfetch` tool fetches HTTP and HTTPS URLs for the agent. It inspects the address a URL resolves to and pins the connection to it (see [Webfetch and private network protection](permissions-and-safety.md#webfetch-and-private-network-protection)). A private or local address always asks before it is fetched — even when your rules allow `webfetch` — and unattended runs (`yukioshi run` without `--mini`, scheduled runs, `serve` triggers) refuse it before connecting. `allow_private` turns that protection off (including the refusal in unattended runs):

```jsonc
{
  "webfetch": {
    "allow_private": true
  }
}
```

With `allow_private: true`, private addresses are fetched under your normal `webfetch` permission rules, with no extra prompt. This option is accepted in global configuration only (`~/.config/yukioshi/yukioshi.json`); project-level configurations cannot enable private fetches (the key is stripped from them). See [Webfetch and private network protection](permissions-and-safety.md#webfetch-and-private-network-protection).

## Shell backend

`shell_options.backend` (`local` default, `docker`, `ssh`) moves shell commands into a container or onto a remote host. Global config only; a project config value is ignored and reported as blocked. Keys: `shell_options.docker.{image, network ("none" default), mount ("project")}` and `shell_options.ssh.{host, user, port, identity_file}`. See [Shell backends](features.md#shell-backends-docker-and-ssh).

## Learning nudges

```json
{ "learning": { "nudges": true, "min_tool_calls": 8, "every_turns": 20 } }
```

Off by default. Accepted in global configuration only; a project configuration cannot turn it on (the key is stripped). Toggle it with `/learning on|off|status`, which writes the global config file. See [Learning nudges](features.md#learning-nudges).

## Environment variables

| Variable                              | Effect                                                    |
| ------------------------------------- | --------------------------------------------------------- |
| `YUKIOSHI_CONFIG`                     | load an extra config file                                 |
| `YUKIOSHI_CONFIG_DIR`                 | load an extra config folder                               |
| `YUKIOSHI_CONFIG_CONTENT`             | load inline JSON config                                   |
| `YUKIOSHI_DISABLE_PROJECT_CONFIG`     | ignore project config files                               |
| `YUKIOSHI_DISABLE_AUTOUPDATE`         | never check for updates (a set `CI` variable does the same) |
| `YUKIOSHI_DISABLE_KEYCHAIN`           | store credentials in a file instead of the OS keychain    |
| `YUKIOSHI_DISABLE_CLAUDE_CODE_SKILLS` | do not read skills from `.claude/` folders                |
| `YUKIOSHI_SKIP_VERIFY`                | turn post-turn verification off                           |
| `YUKIOSHI_PERMISSION`                 | inline JSON merged into `permission`                      |
| `YUKIOSHI_TUI_CONFIG`                 | path of the `cli.json` file to load                       |
| `YUKIOSHI_DB`                         | database file name (relative to the data folder), an absolute path, or `:memory:` |
| `YUKIOSHI_DISABLE_SHARE`              | turn session sharing off                                  |
| `YUKIOSHI_DISABLE_AUTOCOMPACT`        | do not compact long conversations automatically           |
| `YUKIOSHI_DISABLE_MODELS_FETCH`       | do not fetch the model catalog from models.dev            |
| `YUKIOSHI_MODELS_URL`                 | override the models.dev catalog URL (default `https://models.dev/api.json`) |
| `YUKIOSHI_DISABLE_MOUSE`              | turn mouse support in the terminal UI off                 |
| `YUKIOSHI_DISABLE_TERMINAL_TITLE`     | do not set the terminal title                             |
| `YUKIOSHI_HIDE_LOGO`                  | `1` hides the logo on the home screen (default: shown)    |
| `YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS` | enable the `task_parallel` tool (same as `subagents.parallel`) |
| `YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS` | enable background subagents (same as `subagents.background`) |
| `YUKIOSHI_BACKGROUND_SHELL` | enable background shell commands (same as `background_shell.enabled`) |
| `YUKIOSHI_SCHEDULE_MAX_RUN_SECONDS` | max runtime for scheduled task runs in seconds (default `7200` / 2 hours) |
| `YUKIOSHI_FORMATTER_TIMEOUT_SECONDS` | timeout for file formatters in seconds (default `60`)     |
| `YUKIOSHI_GIT_TIMEOUT_MS`             | timeout for git operations in milliseconds (default `120000` / 2 minutes) |
| `YUKIOSHI_RIPGREP_TIMEOUT_MS`         | timeout for ripgrep search in milliseconds (default `120000` / 2 minutes) |
| `YUKIOSHI_UPGRADE_TIMEOUT_MS`         | timeout for `yukioshi upgrade` in milliseconds (default `300000` / 5 minutes) |
| `YUKIOSHI_FETCH_TIMEOUT_MS`           | timeout for HTTP requests and downloads in milliseconds (default `30000` / 30 seconds) |
| `YUKIOSHI_SERVER_PASSWORD`, `YUKIOSHI_SERVER_USERNAME` | protect `yukioshi serve` with a password ([details](permissions-and-safety.md#the-headless-server)) |
