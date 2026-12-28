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
  <a href="#install-update-uninstall">Install</a> ·
  <a href="#your-first-task">First task</a> ·
  <a href="#run-other-coding-agents">Other agents</a> ·
  <a href="#choose-how-it-works">Modes</a> ·
  <a href="#stay-in-control">Safety</a> ·
  <a href="#how-it-compares">Comparison</a> ·
  <a href="#settings">Settings</a> ·
  <a href="#help">Help</a> ·
  <a href="#documentation">Documentation</a>
</p>

YukiOshi Code is a program for your terminal. You tell it in plain language what you
want, and it reads your project, changes files, runs commands and tests, and shows you
the result.

- **Use the model you like.** Connect Claude, ChatGPT, Gemini, Grok, OpenRouter and
  others, or your own server.
- **You set the limits.** Decide what it may do alone, what it must ask about, and what
  it may never do.
- **Put your other agents to work.** Claude Code, Codex, Antigravity and OpenCode can work
  for you in the background.

## Install, update, uninstall

**Install on Linux and macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/ahmed-alxawad/YukiOshiCode/main/install | bash
```

**Install on Windows** (PowerShell, no administrator rights needed)

```powershell
irm https://raw.githubusercontent.com/ahmed-alxawad/YukiOshiCode/main/install.ps1 | iex
```

**Update** (all systems)

```bash
yukioshi upgrade
```

**Uninstall** (all systems)

```bash
yukioshi uninstall
```

At the end, `yukioshi uninstall` prints one more command. Run that too: it deletes the
program file itself. Your settings, sign-ins and sessions stay on your computer until you
[delete their folders](docs/installation.md#uninstalling). To only see what would be
removed, add `--dry-run`.

After installing, open a new terminal and check that it works:

```bash
yukioshi doctor
```

The installer picks the right build for x64 or arm64 and checks the download before it
installs anything. To download it yourself or pick a version, see
[Installation](docs/installation.md).

## Your first task

**1. Connect a model.** Sign in, or paste an API key. You only do this once.

```bash
yukioshi providers login
```

**2. Open YukiOshi in your project.**

```bash
cd your-project
yukioshi
```

**3. Pick a model** with `/models`. YukiOshi never picks one for you.

**4. Say what you want**, for example:

```text
Explain how the login works in this project.
```

```text
The test in test/api.test.ts fails. Find out why and fix it.
```

These are the keys and commands you'll use most:

| Type or press | What happens                                          |
| ------------- | ----------------------------------------------------- |
| `@`           | attach a file                                         |
| `/`           | show all commands and skills                          |
| `%`           | send a task to another coding agent                   |
| `tab`         | change how it works (see [Modes](#choose-how-it-works)) |
| `ctrl+p`      | open the command palette                              |
| `/usage`      | see tokens, cost and the limits of your agents        |
| `/exit`       | close YukiOshi; `yukioshi -c` continues where you left off |

## Run other coding agents

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/agents-dark.svg">
    <img src="assets/readme/agents-light.svg" alt="You talk to YukiOshi Code. Its Rust backend starts Claude Code, Codex, Antigravity and OpenCode, each in a sandbox, and brings back their questions, results and usage." width="900">
  </picture>
</p>

Have you installed Claude Code, Codex, Antigravity or OpenCode, and signed in to them?
Then YukiOshi can run them in the background while you keep working. Start your message
with `%` and the agent's name:

| Type this | What happens |
| --- | --- |
| `%claude fix the failing test` | Claude Code starts on it (`%codex`, `%agy` and `%opencode` work the same way) |
| `%auto add a dark mode` | YukiOshi picks the agent |
| `%plan add a dark mode` | shows which agent it would pick and why, without starting it |
| `%jobs` | lists the jobs; open one to answer it, stop it or resume it |
| `%usage` | shows how much each agent has left |

- **Only you answer their questions.** A model can't allow anything for you.
- **It watches the limits.** The sidebar shows the 5-hour and weekly limits, and 10 % of
  each agent's quota is kept in reserve for you.
- **Your sign-ins stay with the agents.** YukiOshi starts the programs you installed and
  never stores their passwords or tokens.

From the command line, use `yukioshi jobs`. [More about background agents →](docs/agents.md)

## Choose how it works

Press `tab` to change the mode:

| Mode          | Use it to                                                    |
| ------------- | ------------------------------------------------------------ |
| **Build**     | write and change code, fix bugs, run commands                 |
| **Plan**      | work out an approach before anything is changed               |
| **Goal**      | hand over a bigger job and let it work until it's done        |
| **Reasoning** | think through a hard question                                 |
| **Research**  | gather information from your code and the web, with sources   |
| **Auto**      | let YukiOshi pick one of these for each message               |

[More about the modes →](docs/features.md#modes)

## Stay in control

**Out of the box, YukiOshi can change files and run commands in your project without
asking each time.** It does ask before it works outside the project.
If you want to approve every change and command yourself, add this to
`~/.config/yukioshi/yukioshi.json`:

```json
{ "permission": { "edit": "ask", "bash": "ask" } }
```

The permission mode decides how those questions are answered. Change it in the command
palette (`ctrl+p`):

| Permission mode | What it does                                                    |
| --------------- | --------------------------------------------------------------- |
| `manual`        | asks you about everything your rules don't allow (the default)   |
| `auto`          | allows reading and searching, asks about the rest                |
| `auto-all`      | allows everything that isn't forbidden                           |
| `plan`          | only reads, never changes anything                               |
| `review`        | for runs nobody watches: a small model checks each risky action  |

Some protections always apply:

- **Blocked in every mode:** commands that would wipe your disk or home folder. The file
  tools also refuse secrets such as `.env` files and SSH keys, but a shell command can
  still read them, so set `bash` to `ask` if that matters to you.
- **Unknown projects:** their hooks, plugins and local tools only run after you've trusted
  the project with `yukioshi trust`.
- **Your keys** are kept in your system's keychain. Where there is none, for example on a
  server, they go in a file only you can read.

**The sandbox** makes the operating system itself enforce the limits:

| Sandbox for           | Linux         | macOS         | Windows                  |
| --------------------- | ------------- | ------------- | ------------------------ |
| commands              | on by default | on by default | off until you turn it on |
| background agent jobs | on by default | on by default | on by default            |

The Windows sandbox is written in Rust and builds on the open-source one of
[OpenAI Codex](https://github.com/openai/codex). It needs no administrator rights. For
commands it limits [writing, not reading or the network](docs/permissions-and-safety.md#windows) by default.
A new [AppContainer option](docs/permissions-and-safety.md#the-appcontainer-option-new), not yet proven
on a real PC, also closes sign-in data and can block the network.

Agent jobs can also run in Docker or Podman. On Windows they can't yet limit the network
to just the agent's own service, so choose `off` or `full` there.

[More about permissions and safety →](docs/permissions-and-safety.md) ·
[What leaves your computer →](docs/privacy.md)

## What else it can do

| Feature | What you get |
| --- | --- |
| [Goals](docs/features.md#goals) | `/goal make all tests pass` keeps working until a check says it's done |
| [Checks](docs/features.md#post-turn-verification) | runs your type check, linter and tests after a turn and shows the result |
| [Subagents](docs/features.md#subagents) | splits work into parallel tasks |
| [Schedules](docs/features.md#scheduled-tasks) | runs a task at set times, for example every morning |
| [Fallback models](docs/providers.md#fallback-models-and-key-rotation) | switches to another model when one is down or at its limit |
| [Skills](docs/skills.md), [hooks](docs/hooks.md) and [MCP](docs/permissions-and-safety.md#mcp-servers) | adds your own instructions, commands and tools |
| [Browser](docs/features.md#browser-automation) | opens, reads and uses web pages (off by default) |
| [Memory](docs/features.md#project-memory) and [code search](docs/features.md#semantic-code-search) | remembers facts about a project and finds code by meaning (off by default) |
| [Spending limits](docs/features.md#spending-limits) | stops when a cost or token limit is reached |

**In scripts and CI**, `yukioshi run` does one task and exits with a
[clear code](docs/commands.md#exit-codes):

```bash
yukioshi run "explain what src/server does"
yukioshi run --mode auto-all --max-cost 1 "fix the failing test in test/api.test.ts"
yukioshi run --format json "list the TODO comments" > events.jsonl
```

`auto-all` works without asking, so use it only where that's safe.

## How it compares

| | YukiOshi Code<br>0.5.0 | Claude Code<br>2.1.358 | Codex CLI<br>0.180.0 | Antigravity CLI<br>1.5.30 | OpenCode<br>2.6.7 |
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

`yukioshi debug config` shows the settings in use. [All settings →](docs/configuration.md)

**Updates:** if you used the installer above, YukiOshi checks once a day and installs new
minor versions by itself. To update now, run `yukioshi upgrade`.

## Help

Start with `yukioshi doctor`. It checks your installation and says how to fix what it
finds.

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
| | [Development](docs/development.md) | |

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
