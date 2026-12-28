# Commands

Run `yukioshi <command> --help` for every option of a command. All commands
accept `--print-logs`, `--log-level debug|info|warn|error` and `--pure`. The
terminal UI and `run` use a background service; `--standalone` starts a private
server instead, and `--server <url>` connects to a running one.

`--pure` (or `YUKIOSHI_PURE=1`) runs without external plugins, for the server
and the terminal UI. It starts a private server, so it cannot be combined with
`--server` or `attach`, nor used with `service start`, `service restart` or
`pair`, which work with the shared background service.

## Everyday

| Command                         | Does                                                   |
| ------------------------------- | ------------------------------------------------------ |
| `yukioshi [folder]`             | open the terminal UI in a folder (default: the current one) |
| `yukioshi run [message..]`      | send one message without the terminal UI                |
| `yukioshi batch <file.jsonl>`   | run the prompts of a JSONL file one after another, each `{"prompt": "..."}` per line (same flags as `run`; `run --input-format stream-json` reads them from stdin) |
| `yukioshi providers login`      | connect a provider (alias: `yukioshi auth login`; the provider can be given as an argument, and `--method` and `--answer key=value` skip the menus) |
| `yukioshi providers list`       | show connected providers and credentials                |
| `yukioshi providers logout`     | remove a credential                                     |
| `yukioshi models [provider]`    | list the models you can use (`--verbose`, `--refresh`)   |
| `yukioshi trust [folder]`       | trust a repository's hooks, plugins, and commands (`--status`, `--revoke`) |
| `yukioshi checkpoint <action>`  | list, show, restore, or prune durable Git checkpoints (`--session`, `--yes`, `--older-than`) |
| `yukioshi undo`                 | revert the last turn's file changes; drops our unpushed auto-commit; needs `checkpoints.enabled` or `git.auto_commit` (`--session`) |
| `yukioshi worktree <action>`    | create (`new`), `list`, locate (`path`), `remove`, or `prune` Git worktrees for parallel sessions (`--yes`). `prune` removes only clean worktrees YukiOshi made whose commits are all on your current branch, after listing them and asking; with no terminal it removes nothing |
| `yukioshi upgrade [version]`    | upgrade to the latest or a specific version (`-m, --method curl`, the only method this build offers) |
| `yukioshi upgrade --check`      | show the current and newest version; installs nothing |
| `yukioshi changelog [version]`  | print the release notes page address of a version (default: the installed one); nothing is downloaded |
| `yukioshi uninstall`            | remove the cache and downloaded parts; configuration and sessions stay (`--dry-run`, `-f`) |

In the terminal UI, `/settings` opens the settings menu for the common options; `/config` does the same.
In the terminal UI, `/terminal-setup` explains how Shift+Enter and the fallback keys (Ctrl+J, Alt+Enter) add a new line in the prompt. It changes no setting.
`/todo` shows or hides the task checklist in the sidebar, and the choice is kept. A list of three or more tasks can be collapsed; shorter lists always show.
`/title` turns on a terminal title that shows whether the session is working or ready, until you run `/title` again. It is off at every start.
`/rules` shows the permission rules in force in plain words (deny rules marked DENY, each config file's rules, the current agent's own); it is read only, needs no session, and sends nothing to the model.
`/find [words]` opens a list of the loaded messages whose text (prompts, answers, tool names and commands, shell commands) has every word, newest first; choosing one jumps to it. It reads only the messages the terminal UI already holds, so older history is not searched, and it sends nothing. While the `session-find` experiment is on, `/find` is that experiment's in-session bar and the list is in the palette only.

Options for the terminal UI include `-m provider/model`, `--agent`, `-c`
(continue the last session), `-s <id>` (open a session), `--fork`,
`--worktree <name>`, `--prompt`, `--auto` (approve everything that is not
explicitly denied), `--mini` (a minimal interface), `--no-replay`,
`--replay-limit`, and `--verify` / `--skip-verify` (turn post-turn verification on or off).

### `yukioshi run`

| Option                     | Effect                                                      |
| -------------------------- | ----------------------------------------------------------- |
| `-m, --model`              | model as `provider/model`                                   |
| `--agent`                  | mode or agent: `build`, `plan`, `goal`, `reasoning`, `research`, `auto`, or a custom agent; an unknown name stops with an error |
| `--agents`                 | session-only subagents as a JSON object or a path to a JSON file (max 64 KB): `{"name": {"description": "...", "prompt": "...", "tools": ["Read"], "model": "..."}}`. `prompt` is the system prompt; other fields behave like [markdown agent](features.md#subagents) frontmatter. Use them with `--agent <name>` or the task tool. Your parent session's deny rules still apply and `bypassPermissions` is ignored |
| `--architect`              | architect/editor mode: `--architect <planner>[,<editor>]` (each `provider/model`). A read-only planner writes an edit plan, then an editor subagent with its own model applies it. See [Architect/editor mode](features.md#architecteditor-mode) |
| `--mode`                   | permission mode: `manual`, `auto`, `auto-all`, `plan`, or `review` (what it may do without asking; not the same as `--agent auto`; see [review mode](permissions-and-safety.md#review-mode)) |
| `-c, --continue`           | continue the last session                                   |
| `-s, --session`            | continue a session by id                                    |
| `--fork`                   | fork the session before continuing                          |
| `-f, --file`               | attach files                                                |
| `--format json`            | print raw JSON events, one per line                         |
| `--format stream-json`     | the same JSON lines as `json` (one line per event, written while the run goes) |
| `--thinking`               | show the model's reasoning                                  |
| `--variant`                | provider-specific reasoning effort, such as `high` or `minimal` |
| `--command`                | run a slash command; the message becomes its arguments      |
| `--title`                  | name the session (by default a one-shot run is named after its message) |
| `--share`                  | not available in this build |
| `--attach <url>`           | send the message to a running `yukioshi serve`              |
| `-p, --password`           | basic auth password when attaching (`--attach`); defaults to `YUKIOSHI_SERVER_PASSWORD` |
| `-u, --username`           | basic auth username when attaching (`--attach`); defaults to `YUKIOSHI_SERVER_USERNAME` or `yukioshi` |
| `--dir`                    | folder to run in                                            |
| `--worktree <name>`        | run in a Git worktree of this project (created if needed; see [Features](features.md#worktrees)) |
| `--port <port>`            | port for the local server                                   |
| `-i, --interactive`        | run in direct interactive split-footer mode                 |
| `--auto`                   | auto-approve permissions that are not explicitly denied (dangerous) |
| `--verify`, `--skip-verify` | turn post-turn verification on or off                      |
| `--summary`, `--no-summary` | print the files changed after the turn (defaults to on)     |
| `--output-schema <schema>` | the final answer must match this JSON Schema (a file, or inline JSON); stdout then holds only that answer, as JSON |
| `--max-turns <n>`          | stop after this many model turns                            |
| `--max-cost <dollars>`     | stop once this run has cost this much (subagents included; models without prices count as free) |
| `--timeout <seconds>`      | stop the run cleanly after this many seconds (exit code 7); `0`, the default, means no limit |
| `yukioshi run "/name args"` | a slash command the server knows runs as `--command`; any other text is sent to the model as a prompt |

#### Exit codes

| Code | Meaning |
| ---- | ------- |
| 0    | finished; a goal worked on in this run is done |
| 1    | an error: it could not start (no model chosen, an unknown model or `--agent`), the provider failed, or the answer did not match `--output-schema` |
| 3    | a goal needs you: its check asked for a decision or access, or a permission was refused |
| 4    | a goal used all its rounds (`goal.max_rounds`); `/goal resume` continues it |
| 5    | stopped at `--max-turns` |
| 6    | stopped by a spending limit: `--max-cost` or the `budget` setting |
| 7    | stopped at `--timeout` |
| 129  | terminated by `SIGHUP` (cleanly stopped registered child processes) |
| 130  | terminated by `SIGINT` (Ctrl+C; cleanly stopped registered child processes) |
| 143  | terminated by `SIGTERM` (cleanly stopped registered child processes) |

For 3 to 6, the reason is printed on stderr. With `--format json`, a run ends
with a `result` event that carries the same information:

```json
{"type":"result","sessionID":"ses_…","exit_code":5,"reason":"max_turns","turns":3,"cost":0.42,"message":"Stopped after 3 turns (--max-turns 3)."}
```

`reason` is one of `done`, `error`, `invalid_output`, `goal_blocked`,
`goal_rounds`, `max_turns`, `max_cost`, `budget`, or `timeout`. With `--output-schema`,
the event also has the answer as `structured`.

#### Structured answers

```bash
yukioshi run --output-schema '{"type":"object","properties":{"risk":{"enum":["low","high"]},"files":{"type":"array","items":{"type":"string"}}},"required":["risk","files"]}' \
  "review the staged changes" | jq .risk
```

The model must answer through the schema; anything else it writes goes to
stderr. `--output-schema` cannot be combined with `--command`.

#### Piping input

Text piped into `run` becomes the message, or is added to it:

```bash
git diff | yukioshi run "review this change"
cat error.log | yukioshi run
```

When you give a message and nothing arrives on stdin within 3 seconds,
`run` continues without stdin and says so. This keeps scripts and other
programs that start YukiOshi with an open, unused pipe from waiting forever.
Run with `< /dev/null` to skip the wait.

### `yukioshi schedule`

Manage recurring prompts run by your operating system's background scheduler (crontab on Linux/macOS or Task Scheduler on Windows).

| Subcommand | Effect |
| ---------- | ------ |
| `yukioshi schedule add "<cron>" "<prompt>"` | schedule a prompt (options: `--name`, `--dir`, `--model`, `--agent`, and `--auto` to approve every action or `--review` to have a model decide them) |
| `yukioshi schedule list` | list configured scheduled jobs, schedules, next run times, and statuses |
| `yukioshi schedule blueprints` / `schedule add --blueprint <id>` | list ready-made tasks (creates nothing), or add one with the same checks, permission flags and confirmation output as `schedule add` |
| `yukioshi schedule run <id>` | execute the scheduled job immediately |
| `yukioshi schedule logs <id>` | view output logs of previous runs |
| `yukioshi schedule enable <id>` | enable a scheduled job |
| `yukioshi schedule disable <id>` | disable a scheduled job |
| `yukioshi schedule remove <id>` | remove a scheduled job and clean up its entry from the system scheduler |

### `yukioshi watch`

`yukioshi watch [dir] [--mode review|plan|auto] [--model provider/model] [--dry-run] [--once]` watches the git repository for comment lines ending in `AI!` or `AI?` and starts a run for each one. Nothing runs unless you start it. See [Watch mode](features.md#watch-mode).

## Sessions and data

| Command                         | Does                                                   |
| ------------------------------- | ------------------------------------------------------ |
| `yukioshi session list`         | list sessions (`-n, --max-count`, `--format table\|json`) |
| `yukioshi session delete <id>`  | delete a session                                        |
| `yukioshi export [id]`          | export a session as JSON (`--sanitize` redacts sensitive data) |
| `yukioshi import <file or url>` | import a session: an exported JSON file, a share URL, or a Claude Code or Codex conversation (`.jsonl`) |
| `yukioshi import --from claude` | import this folder's newest Claude Code conversation (`--from codex` for Codex) |
| `yukioshi stats`                | token use and cost (`--days`, `--models`, `--tools`, `--project`) |
| `yukioshi tasks`                | background shell jobs and background subagents of a session (`--session`, `--format json`; read-only) |
| `yukioshi tasks --all`          | all your sessions with id, folder and whether one is running (`--format json`; read-only) |
| `yukioshi browser login add <origin>`, `login list`, `login remove <origin>` | save, list or remove the sign-ins the browser may fill on a website (`https://` origin, or `http://` to this computer); the password is asked hidden and kept in the OS keychain |

In the TUI, `/diff` shows the files changed by the latest turn. `/loop 5m <prompt>`
runs a prompt again on an interval, and `/loop <prompt>` lets the agent pick the
delay; it is on unless `"loop": { "enabled": false }`. See [Features](features.md#loop).

## Agents, plugins, and MCP

| Command                                  | Does                                     |
| ---------------------------------------- | ---------------------------------------- |
| `yukioshi agent create`, `agent list`    | create or list custom agents (`create` takes `--path`, `--description`, `--mode`, `--permissions`, `--model`) |
| `yukioshi agent validate`                 | check every discovered agent markdown file for unknown fields/tools, invalid models, duplicate names, and ignored `bypassPermissions` (`--format json`) |
| `yukioshi agent show <name>`              | print the resolved agent as JSON: source file, description, model, steps, and final merged permission rules |
| `yukioshi plugin add <package or git-url> [plugin]` | install an npm or Git plugin into the global config, or skills, commands, and agents from a Claude Code plugin or marketplace (`--name` sets the folder name; a Claude Code plugin first shows what it will install and asks, and `--yes` skips that review; see [Features](features.md#claude-code-plugins-and-marketplaces)) |
| `yukioshi plugin list`, `plugin check`, `plugin update`, `plugin remove <name>` | list, check for updates, update, or remove plugins |
| `yukioshi mcp add`, `list`, `auth`, `logout`, `debug` | manage MCP servers and their sign-in (`add` takes `--url`, `--env`, `--header`) |
| `yukioshi skill add <source>...`, `skill list`, `skill remove <name>` | install, list, or remove skills from many sources at once: git URLs, local folders, and `.zip`/`.tar.gz` archives. Flags: `--select a,b` (only those skills), `--list` (show what is found, install nothing), `--from-file skills.txt` (one source per line, `#` comments), `--force` (replace an installed source), `--name` (single source only), `--global` (default) or `--project` (trusted project). Prints an installed/skipped/failed summary and exits 1 if any source failed (see [Skills](skills.md#installing-skills-from-git)) |
| `yukioshi skill update <name>` | re-fetch an installed skill source from where it came from; the copy with local edits is kept and the update stops unless `--force` is given (a copy installed before this version has no baseline and needs `--force` too) |
| `yukioshi skill doctor` | show how much context each installed skill's name and description take, as a rough token estimate; reads local files only |
| `yukioshi skill journey` | timeline of the skills the agent learned for itself (learned, updated, last used) and which were retired to `.archive`; reads local files only; memories are not shown |
| `yukioshi skill pin <name>`, `skill unpin <name>` | pin or unpin one of your global skills; a pinned skill cannot be archived or removed by `skill remove` until unpinned (see [Skills](skills.md)) |
| `yukioshi skill archive <name>`, `skill restore <name>` | move a global skill out of the loaded skills into `skill-archive` and back (newest copy); never deletes or overwrites; bundled, project and unknown skills are refused |
| `yukioshi hooks list` | list the hooks in your config and the project's config, where each comes from, and which are not active (a project that is not trusted); secrets are masked and no hook is run |

## Servers and integrations

| Command                         | Does                                                   |
| ------------------------------- | ------------------------------------------------------ |
| `yukioshi serve`                | run without the terminal UI (`--port`, `--hostname`, `--mdns`, `--mdns-domain`, `--cors`; set `YUKIOSHI_SERVER_PASSWORD`, or use the password it prints) |
| `yukioshi service <action>`     | `start`, `stop`, `restart`, or show the `status` of the background service |
| `yukioshi attach <url>`         | open the terminal UI against a running server (`-p`, `-u`, `--dir`, `-c`, `-s`, `--fork`, `--mini`, `--no-replay`, `--replay-limit`) |
| `yukioshi acp`                  | start an Agent Client Protocol server for editors (`--cwd`, `--login`) |
| `yukioshi pr <number>`          | check out a pull request and open a session on it       |

## Troubleshooting

| Command                         | Does                                                   |
| ------------------------------- | ------------------------------------------------------ |
| `yukioshi doctor`               | check the installation, config, provider keys, Git, ripgrep, sandbox, clipboard, and writable state (`--network`, `--format json`) |
| `yukioshi status`               | show the version, paths and background service state without the TUI; adds the model and sign-in names when the service is running; never starts a service |
| `yukioshi logs [--lines N]`     | show the log file path and its last N lines (default 50), secrets masked |
| `yukioshi dump [--out FILE]`    | write a local, redacted diagnostic file (private to you); nothing is sent anywhere |
| `yukioshi bug-report [--yes]`   | write a local, redacted bug report file only after you answer yes (or pass `--yes`); nothing is collected or sent |
| `yukioshi backup [--out FILE]`  | write a private archive of settings, skills, commands, agents and pins (secrets masked or left out); `yukioshi import-backup FILE [--yes]` shows the plan first, and hooks, commands, permissions and replacements need your own yes |
| `yukioshi debug config`         | print the configuration sources, with secrets masked    |
| `yukioshi debug paths`          | print YukiOshi's data, config, and cache folders        |
| `yukioshi debug sandbox`        | whether the OS sandbox can run here, and what `sandbox.enabled` does (`--format json`) |
| `yukioshi debug skill`          | list the skills it found                                |
| `yukioshi debug file …`         | `search`, `list`, or `read` files as the agent does     |
| `yukioshi debug agents`         | list all agents                                         |
| `yukioshi debug heap-dump`      | write a heap snapshot of the running server             |
| `yukioshi debug repo-map`       | print the repo map (`--tokens`)                         |
| `yukioshi debug scrap`          | list all known projects                                 |
| `yukioshi debug startup`        | print startup timing                                    |
| `yukioshi debug agent <name>`   | show an agent's resolved configuration                  |
| `yukioshi debug info`           | version and environment details for bug reports         |
| `yukioshi db [query], db path`  | open an interactive sqlite3 shell, run a query (`--format json\|tsv`), or print the database path |
| `yukioshi completion`           | print a shell completion script for bash, zsh, fish, or PowerShell         |

## When a command fails

A command that fails prints one message that says what went wrong and what to
do next, and exits with status 1. It does not print a stack trace, and API keys
are masked. For example:

| You see | Do this |
| ------- | ------- |
| `No model selected` or `No providers are available` | `yukioshi providers login`, then pass `--model provider/model` or set `"model"` in `yukioshi.json` |
| `Model not found: x/y` | `yukioshi models` lists the names; if the provider is set up in the project's own config, run `yukioshi trust .` first |
| `Session not found` | `yukioshi session list` shows the IDs |
| `Agent not found` | `yukioshi agent list` shows the agents |
| `Config file ... is not valid JSON(C)` or `Configuration is invalid` | fix the file and key named in the message; `yukioshi debug config` shows what is read |
| `... needs an interactive terminal` | name the provider, session, or server on the command line instead of using the menu, for example `yukioshi providers login anthropic` |
| `Port ... is already in use` | `yukioshi serve --port <other>` (`--port 0` picks a free one) |
| `Could not reach <host>` | check your connection, VPN or proxy, and the provider's `baseURL`; keys are sent only to that host and are never written to logs |
| `Invalid cron expression` | five fields in quotes, for example `yukioshi schedule add "0 9 * * 1-5" "summarize recent commits"` |

For errors with no specific advice, add `--print-logs --log-level debug` and run
the command again; with that flag the stack trace is shown too.
