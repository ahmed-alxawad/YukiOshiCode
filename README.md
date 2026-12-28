<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/header-dark.png">
    <img src="assets/readme/header-light.png" alt="YukiOshi Code" width="560">
  </picture>
</p>

<h3 align="center">The coding agent for your terminal that also runs your other coding agents.</h3>

<p align="center">
  <a href="https://github.com/ahmed-alxawad/YukiOshiCode/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ahmed-alxawad/YukiOshiCode?label=release&color=155eef"></a>
  <a href="https://github.com/ahmed-alxawad/YukiOshiCode/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/ahmed-alxawad/YukiOshiCode/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Linux, macOS and Windows" src="https://img.shields.io/badge/Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-0a6d92">
  <a href="LICENSE"><img alt="License: proprietary" src="https://img.shields.io/badge/license-proprietary-lightgrey"></a>
</p>

<p align="center">
  <a href="#install-update-uninstall"><b>Install</b></a> ·
  <a href="#your-first-task"><b>First task</b></a> ·
  <a href="#run-other-coding-agents"><b>Other agents</b></a> ·
  <a href="#the-backend"><b>Backend</b></a> ·
  <a href="#security"><b>Security</b></a> ·
  <a href="#all-features"><b>All features</b></a> ·
  <a href="#how-it-compares"><b>Comparison</b></a> ·
  <a href="#help"><b>Help</b></a>
</p>

<p align="center">
  <img src="assets/readme/session.png" alt="YukiOshi Code in a terminal. It was asked to fix a failing test: it read the file, corrected one line, ran the tests and reports that they pass. The sidebar shows tokens, cost and the changed file." width="900">
</p>

You say in plain language what you want. YukiOshi Code reads your project, changes files,
runs commands and tests, and shows you the result.

<table>
  <tr>
    <td width="33%" valign="top"><b>🧠 The model you like</b><br>Claude, ChatGPT, Gemini, Grok, OpenRouter and others, or your own server.</td>
    <td width="33%" valign="top"><b>🤝 Your other agents too</b><br>Claude Code, Codex, Antigravity and OpenCode work for you in the background.</td>
    <td width="33%" valign="top"><b>🛡️ You set the limits</b><br>You decide what it may do alone, what it must ask about and what it may never do.</td>
  </tr>
  <tr>
    <td valign="top"><b>📦 Sandboxed</b><br>The operating system itself limits what background agents can touch, and on Linux and macOS commands too.</td>
    <td valign="top"><b>📊 Usage in view</b><br>Tokens, cost, and the 5-hour and weekly limits of your agents.</td>
    <td valign="top"><b>↩️ Easy to undo</b><br>See every changed file, and take changes back with <code>/undo</code>.</td>
  </tr>
</table>

## Install, update, uninstall

**Install on Linux and macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/ahmed-alxawad/YukiOshiCode/main/install | bash
```

**Install on Windows** (no administrator rights needed)

```powershell
irm https://raw.githubusercontent.com/ahmed-alxawad/YukiOshiCode/main/install.ps1 | iex
```

Then open a new terminal and check that everything works:

```bash
yukioshi doctor
```

**Update.** YukiOshi checks once a day and installs new minor versions by itself. To update
right now:

```bash
yukioshi upgrade
```

**Uninstall.** At the end, this prints one more command. Run that too: it deletes the
program file itself.

```bash
yukioshi uninstall
```

Your settings, sign-ins and sessions stay on your computer until you
[delete their folders](docs/installation.md#uninstalling). Add `--dry-run` to only see what
would be removed.

[Other ways to install, versions and going back →](docs/installation.md)

## Your first task

<p align="center">
  <img src="assets/readme/start.png" alt="The start screen of YukiOshi Code 0.5.0 with the logo and the field for your message." width="720">
</p>

**1. Connect a model.** Sign in, or paste an API key. You only do this once.

```bash
yukioshi providers login
```

**2. Open YukiOshi in your project.**

```bash
cd your-project
yukioshi
```

**3. Pick a model.** Type `/models`. YukiOshi never picks one for you.

**4. Say what you want**, for example:

```text
Explain how the login works in this project.
```

```text
The test in test/api.test.ts fails. Find out why and fix it.
```

### The keys you'll use most

| Type or press | What happens |
| --- | --- |
| `@` | attach a file |
| `/` | show all commands and skills |
| `%` | send a task to another coding agent |
| `shift+tab` | change the mode |
| `ctrl+p` | open the command palette |
| `/usage` | see tokens, cost and the limits of your agents |
| `/undo` | take back the last message and its file changes |
| `/exit` | close YukiOshi; `yukioshi -c` continues where you left off |

### Six ways to work

Press `shift+tab` to change the mode.

| Mode | Use it to |
| --- | --- |
| **Build** | write and change code, fix bugs, run commands |
| **Plan** | work out an approach before anything is changed |
| **Goal** | hand over a bigger job and let it work until it's done |
| **Reasoning** | think through a hard question |
| **Research** | gather information from your code and the web, with sources |
| **Auto** | let YukiOshi pick one of these for each message |

[More about the modes →](docs/features.md#modes)

## Run other coding agents

Have you installed Claude Code, Codex, Antigravity or OpenCode, and signed in to them?
Then YukiOshi can run them in the background while you keep working. In your
project folder, start your message with `%` and the agent's name:

| Type this | What happens |
| --- | --- |
| `%claude fix the failing test` | Claude Code starts on it |
| `%codex …` `%agy …` `%opencode …` | the same with Codex, Antigravity or OpenCode |
| `%auto add a dark mode` | YukiOshi picks the agent |
| `%plan add a dark mode` | shows which agent it would pick and why, without starting it |
| `%jobs` | lists the jobs; open one to answer it, stop it or resume it |
| `%usage` | shows how much each agent has left |

- **Only you answer their questions.** A model can't allow anything for you.
- **They stay within their limits.** Up to 8 jobs run at once, each for at most 60 minutes
  and 50 turns, and 10 % of each agent's quota is kept for you. You can change all of these.
- **Your sign-ins stay with the agents.** YukiOshi starts the programs you installed and
  never stores their passwords or tokens.

From the command line, use `yukioshi jobs`. [More about background agents →](docs/agents.md)

## The backend

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/agents-dark.svg">
    <img src="assets/readme/agents-light.svg" alt="You talk to YukiOshi Code. Its Rust backend starts Claude Code, Codex, Antigravity and OpenCode, each in a sandbox, and brings back their questions, results and usage." width="900">
  </picture>
</p>

A small program written in Rust runs the other agents. It comes with YukiOshi and starts
when you need it.

| Part | What it does |
| --- | --- |
| **Job engine** | starts, steers, stops and resumes the jobs, and keeps the rest in a queue |
| **Agent connections** | talk to each agent through its own structured interface |
| **Router** | picks agent and model for `%auto`, from the task and what each agent has left |
| **Usage monitor** | reads the 5-hour, weekly and per-model limits |
| **Handbook** | knows the commands of all four agents, so a model can look them up offline and with few tokens |
| **Job tools** | let an agent start and steer jobs of the other agents, never with more rights than its own |
| **Sandbox** | wraps every job: bubblewrap on Linux, Seatbelt on macOS, AppContainer on Windows |
| **Supervisor** | ends a job together with everything it started |
| **Store** | saves each job on your disk, so it can go on after a restart |
| **Terminals** | keep running when the backend restarts |
| **Browser control** | a second Rust program that drives your installed Brave, Chrome, Chromium or Edge |

Only your own user account can connect to it. To keep it running after you close YukiOshi, use
`yukioshi jobs service install --yes`.

The terminal interface, the models and the tools run in a background service of their own,
written in TypeScript on the base of [opencode](https://github.com/anomalyco/opencode) 2.6.7.

## Security

> [!IMPORTANT]
> Out of the box, YukiOshi can change files and run commands **in your project** without
> asking each time. It asks before it works outside the project.

To approve every change and command yourself, add this to
`~/.config/yukioshi/yukioshi.json`:

```json
{ "permission": { "edit": "ask", "bash": "ask" } }
```

### Permission modes

Change the mode in the command palette (`ctrl+p`). A rule that forbids something always wins.

| Mode | What it does |
| --- | --- |
| `manual` | asks you about everything your rules don't allow (the default) |
| `auto` | allows reading and searching, asks about the rest |
| `auto-all` | allows everything that isn't forbidden |
| `plan` | only reads, never changes anything |
| `review` | for runs nobody watches: a small model checks each risky action |

### Sandbox

The operating system itself enforces these limits:

| Sandbox for | Linux | macOS | Windows |
| --- | --- | --- | --- |
| commands | ✅ on by default | ✅ on by default | 🟡 off until you turn it on |
| background agent jobs | ✅ on by default | ✅ on by default | ✅ on by default |

<details>
<summary><b>Details for Windows, Docker and Podman</b></summary>

- The Windows sandbox is written in Rust and builds on the open-source one of
  [OpenAI Codex](https://github.com/openai/codex). It needs no administrator rights.
- For commands on Windows it limits
  [writing, not reading or the network](docs/permissions-and-safety.md#windows) by default. A new
  [AppContainer option](docs/permissions-and-safety.md#the-appcontainer-option-new), not yet
  proven on a real PC, also closes sign-in data and can block the network.
- Agent jobs can run in Docker or Podman instead, if you set that up.
- On Windows, agent jobs can't yet limit the network to just the agent's own service. Choose
  `off` or `full` there.

</details>

### All protections

| Protection | What it does |
| --- | --- |
| **Hard blocks** | commands that would wipe your disk or home folder are refused in every mode |
| **Secret files** | the file tools refuse `.env` files, SSH keys and other sign-in data |
| **Project trust** | hooks, plugins and local tools of an unknown project run only after `yukioshi trust` |
| **Trust check** | if a project's hooks, plugins or tools change, they stop until you trust it again |
| **Secret masking** | known kinds of keys and tokens are masked in results and logs |
| **Keychain** | your keys are kept in your system's keychain, or in a file only you can read where there is none |
| **Private network** | fetching a page from your own network needs your yes |
| **MCP servers** | local ones get only a short list of environment variables, not your keys |
| **Network of agent jobs** | on Linux and macOS, a job reaches only its own service and the hosts you allow |
| **Server password** | `yukioshi serve` never runs without a password |
| **Checked downloads** | the installer and the updater compare checksums before they install anything |
| **Spending limits** | work stops at the cost or token limit you set |
| **Audit log** | a local record of what the agent did (off by default) |

> [!NOTE]
> No protection is complete. A shell command can still read files the file tools refuse, such
> as `.env`, so set `bash` to `ask` if that matters to you. Releases are not signed yet.
> [What is not protected →](docs/security-model.md#what-is-not-protected)

[Permissions and safety →](docs/permissions-and-safety.md) ·
[Security model →](docs/security-model.md) ·
[What leaves your computer →](docs/privacy.md)

## All features

Features marked ⚙️ are off until you turn them on.

**Working on code**

| Feature | What you get |
| --- | --- |
| [Goals](docs/features.md#goals) | `/goal make all tests pass` keeps working until a check says it's done |
| [Reviews](docs/features.md#review-commit-and-pull-requests) | `/review` and `/security-review` check your changes, a branch or a pull request |
| [Subagents](docs/features.md#subagents) | splits work into parallel tasks |
| [Worktrees](docs/features.md#worktrees) | several sessions on one project without getting in each other's way |
| [Background commands](docs/features.md#background-shell-commands) ⚙️ | long commands run on while you keep working |
| [Web pages](docs/features.md#web-fetching) | reads pages you point it to |
| [Checks after a turn](docs/features.md#post-turn-verification) ⚙️ | runs your type check, linter and tests and shows the result |
| [Checkpoints](docs/features.md#git-checkpoints) ⚙️ | saves each changed turn in Git, so you can go back |
| [Architect mode](docs/features.md#architecteditor-mode) ⚙️ | one model plans, another one edits |

**Finding and remembering**

| Feature | What you get |
| --- | --- |
| [Sessions](docs/features.md#also-included) | continue, fork, search, export and import conversations, also from Claude Code and Codex |
| [Code search](docs/features.md#semantic-code-search) ⚙️ | finds code by meaning |
| [Code graph](docs/features.md#code-graph) and [repo map](docs/features.md#repo-map) ⚙️ | show how the parts of a project are connected |
| [Code navigation](docs/features.md#code-navigation) ⚙️ | go to definitions and references with language servers |
| [Memory](docs/features.md#project-memory) ⚙️ | remembers facts about a project |
| [Web search](docs/features.md#web-search) ⚙️ | searches the web with the provider you choose |
| [Browser](docs/features.md#browser-automation) ⚙️ | opens, reads and uses web pages |

**Running by itself**

| Feature | What you get |
| --- | --- |
| [Schedules](docs/features.md#scheduled-tasks) | runs a task at set times, for example every morning |
| [Loop](docs/features.md#loop) | repeats a prompt, for example to watch a deployment |
| [Watch mode](docs/features.md#watch-mode) | write a comment ending in `AI!` and it makes the change |
| [Scripts](docs/commands.md#yukioshi-run) and [GitHub Actions](docs/github-action.md) | `yukioshi run` does one task and exits with a clear code |
| [Fallback models](docs/providers.md#fallback-models-and-key-rotation) ⚙️ | switches to another model when one is down or at its limit |
| [Triggers](docs/features.md#triggers) ⚙️ | other systems start a run through your own server |

**Making it yours**

| Feature | What you get |
| --- | --- |
| [Skills](docs/skills.md) | reusable instructions for tasks you do often |
| [Hooks](docs/hooks.md) | run your own commands when something happens |
| [MCP servers](docs/permissions-and-safety.md#mcp-servers) | connect more tools |
| [Claude Code plugins](docs/features.md#claude-code-plugins-and-marketplaces) | use the skills, commands and agents of plugins you already know |
| [Own agents and commands](docs/features.md#also-included) | with their own prompt, model and rights |
| [Editors](docs/features.md#also-included) | connect an editor that supports the Agent Client Protocol |
| [Themes](docs/appearance.md) | change colours and layout |
| [Docker and SSH](docs/features.md#shell-backends-docker-and-ssh) ⚙️ | run commands in a container or on another computer |

<details>
<summary><b>Examples for scripts and CI</b></summary>

```bash
yukioshi run "explain what src/server does"
yukioshi run --mode auto-all --max-cost 1 "fix the failing test in test/api.test.ts"
yukioshi run --format json "list the TODO comments" > events.jsonl
```

`auto-all` works without asking, so use it only where that's safe.
[All exit codes →](docs/commands.md#exit-codes)

</details>

## How it compares

| | YukiOshi Code<br>0.5.1 | Claude Code<br>2.1.358 | Codex CLI<br>0.180.0 | Antigravity CLI<br>1.5.30 | OpenCode<br>2.6.7 |
| --- | :---: | :---: | :---: | :---: | :---: |
| Use models from many makers | ✅ | ❌ | 🟡 | 🟡 | ✅ |
| Sign in with a subscription you already have | ✅ | ✅ | ✅ | ✅ | ✅ |
| Plan first, change later | ✅ | ✅ | ✅ | ✅ | ✅ |
| Subagents | ✅ | ✅ | ✅ | ✅ | ✅ |
| Skills and MCP servers | ✅ | ✅ | ✅ | ✅ | ✅ |
| Hooks | ✅ | ✅ | ✅ | ✅ | 🟡 |
| JSON output for scripts | ✅ | ✅ | ✅ | ✅ | ✅ |
| Keeps working until a goal is met | ✅ | ✅ | ✅ | ✅ | 🟡 |
| Runs tasks at set times | ✅ | ✅ | ❌ | 🟡 | ❌ |
| Runs your tests and type check after a turn | ✅ | 🟡 | ❌ | ❌ | ❌ |
| Switches to another model when one fails | ✅ | ✅ | ❌ | 🟡 | ❌ |
| Spending limit you can set | ✅ | 🟡 | 🟡 | ❌ | 🟡 |
| Controls a browser | ✅ | ✅ | 🟡 | ✅ | ❌ |
| Remembers across sessions | ✅ | ✅ | ✅ | 🟡 | ❌ |
| Hands tasks to other makers' agents | ✅ | ❌ | ❌ | ❌ | ❌ |
| Undo for file changes | ✅ | ✅ | ❌ | 🟡 | ✅ |
| Sandbox on Linux and macOS | ✅ | ✅ | ✅ | ✅ | ❌ |
| Sandbox on Windows itself | 🟡 | ❌ | ✅ | ✅ | ❌ |
| Updates itself | ✅ | ✅ | 🟡 | ✅ | 🟡 |
| Open source | ❌ | ❌ | ✅ | ❌ | ✅ |

✅ yes · 🟡 partly, or only in some setups · ❌ no, or we found nothing about it in the
official documentation

Some of these are off until you turn them on, in YukiOshi Code too: checks after a turn,
browser, memory and handing tasks to other agents, for example. As of 28 December 2026,
from each maker's own documentation and source code. These tools change quickly. If
something is out of date, please [tell us](https://github.com/ahmed-alxawad/YukiOshiCode/issues).

## Settings

Your settings are in `~/.config/yukioshi/yukioshi.json`. A project can have its own
`yukioshi.json`. Everything is optional, for example:

```jsonc
{
  "model": "anthropic/claude-sonnet-4-5",   // the model to start with
  "permission": { "edit": "ask" },          // ask before changing files
  "budget": { "daily": 10 },                // stop at 10 dollars a day
  "autoupdate": "notify"                    // tell me about updates, don't install them
}
```

`/settings` opens the common ones in a menu, and `yukioshi debug config` shows what is in use.
[All settings →](docs/configuration.md)

## Help

Start with `yukioshi doctor`. It checks your installation and says how to fix what it finds.

| Problem | What to do |
| --- | --- |
| `yukioshi` isn't found | open a new terminal, so that it picks up the changed `PATH` |
| No model selected | run `yukioshi providers login`, then choose one with `/models` |
| `Model not found` | run `yukioshi models` to see the right names |
| A project's hooks or plugins don't run | run `yukioshi trust` in that project if you trust it |
| A new version causes trouble | [go back to the previous one](docs/installation.md#rolling-back) |

Still stuck? [Open an issue](https://github.com/ahmed-alxawad/YukiOshiCode/issues) and
add the output of `yukioshi debug info`. Check it for private details first. Please report
security problems privately, as described in [SECURITY.md](SECURITY.md).

## Documentation

| Start here | Go deeper | Look it up |
| --- | --- | --- |
| [Installation](docs/installation.md) | [Features](docs/features.md) | [Commands](docs/commands.md) |
| [Providers and models](docs/providers.md) | [Skills](docs/skills.md) | [Settings](docs/configuration.md) |
| [Permissions and safety](docs/permissions-and-safety.md) | [Hooks](docs/hooks.md) | [Security model](docs/security-model.md) |
| [Coming from opencode](docs/migration-from-opencode.md) | [GitHub Actions](docs/github-action.md) | [Privacy](docs/privacy.md) |
| [Upgrading from 0.4.2](docs/upgrade-from-0.4.md) | [Background agents](docs/agents.md) | [Themes and appearance](docs/appearance.md) |
| | [Development](docs/development.md) · [Moving to Rust](docs/migrate-rust.md) | |

## License

YukiOshi Code is proprietary, closed-source software: © 2026
[YukiOshi](https://yukioshi.com), all rights reserved. You may install and use the
official releases. The source code is public for a limited testing period only and may
not be copied, changed or redistributed. See [LICENSE](LICENSE).

It is built on [opencode](https://github.com/anomalyco/opencode) and other open-source
projects. Those parts keep their own licenses, listed in [NOTICE.md](NOTICE.md) and
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

<sub>The names of other products belong to their owners. YukiOshi is not affiliated with
them.</sub>
