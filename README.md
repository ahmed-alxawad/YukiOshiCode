<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/header-dark.png">
    <img src="assets/readme/header-light.png" alt="YukiOshi Code" width="560">
  </picture>
</p>

<h3 align="center">The coding agent for your terminal that works with any model.</h3>

<p align="center">
  Give it a task in plain language, decide what it may do,<br>
  and see the evidence before you accept the work.
</p>

<p align="center">
  <a href="https://github.com/ahmed-alxawad/YukiOshiCode/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ahmed-alxawad/YukiOshiCode?label=release&color=155eef"></a>
  <a href="https://github.com/ahmed-alxawad/YukiOshiCode/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/ahmed-alxawad/YukiOshiCode/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="Linux, macOS and Windows" src="https://img.shields.io/badge/Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-0a6d92">
  <a href="LICENSE"><img alt="License: proprietary" src="https://img.shields.io/badge/license-proprietary-lightgrey"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#stay-in-control">Safety</a> ·
  <a href="#what-it-can-do">Features</a> ·
  <a href="#documentation">Documentation</a>
</p>

## Install

**Linux and macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/ahmed-alxawad/YukiOshiCode/main/install | bash
```

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/ahmed-alxawad/YukiOshiCode/main/install.ps1 | iex
```

You get one program for x64 or arm64, checked against the release's `SHA256SUMS`.
Installs made this way [update themselves](docs/installation.md#automatic-updates)
to new minor and patch releases, and you can turn that off.

## Quick start

```bash
cd your-project
yukioshi providers login   # connect a model: sign in or paste an API key
yukioshi                   # open YukiOshi in this folder
```

Then say what you want in plain language, for example *"find out why the login test
fails and fix it"*.

| Type or press | What happens                                                   |
| ------------- | -------------------------------------------------------------- |
| `tab`         | change the mode: Build, Plan, Goal, Reasoning, Research, Auto   |
| `@`           | attach a file                                                  |
| `/`           | show all slash commands and skills                             |
| `/usage`      | see the tokens and cost of this session and recent days        |
| `ctrl+p`      | open the command palette                                       |

For scripts and CI, `yukioshi run` answers one message and exits:

```bash
yukioshi run "explain what src/server does"
yukioshi run --mode auto "fix the failing test in test/api.test.ts"
```

## Stay in control

- **Five permission modes.** From `manual`, which asks you, to `auto-all`. Destructive
  commands and secret files stay blocked in every mode.
- **An optional sandbox** on Linux and macOS keeps shell commands inside the project.
  It is off until you turn it on. Windows has no sandbox yet, so rely on the permission
  modes there.
- **Trust comes first.** A project's hooks, plugins and local tools don't run until you
  trust that project.
- **Keys stay in your system's keychain**, not in plain files.

[Permissions and safety →](docs/permissions-and-safety.md)

## What it can do

| Feature | What you get |
| --- | --- |
| **Any model** | Claude, Codex, Gemini, Grok, Kimi, Z.AI, OpenRouter, NVIDIA NIM and any OpenAI-compatible server. If one fails, a [fallback model](docs/providers.md#fallback-models-and-key-rotation) takes over. |
| **Works until it's done** | [`/goal`](docs/features.md#goals) keeps going until a check says the work is finished. [`yukioshi schedule`](docs/features.md#scheduled-tasks) runs tasks at set times. |
| **Checks its own work** | After a turn, YukiOshi can run your type check, linter and tests and [show what passed](docs/features.md#post-turn-verification). |
| **Subagents** | Split work into [parallel tasks](docs/features.md#subagents), each in its own Git worktree if you like. |
| **Browser** | Let the agent open, read and use web pages with [Playwright](docs/features.md#browser-automation). Off by default. |
| **Other agents** | Hand a task to Claude Code, Codex or Gemini CLI that you [already have installed](docs/features.md#delegating-to-other-agents). Off by default. |
| **Remembers and finds** | Project [memory](docs/features.md#project-memory), [code search by meaning](docs/features.md#semantic-code-search) and a code graph. Off by default. |
| **Fits your setup** | MCP servers, [skills](docs/skills.md), Claude Code-compatible [hooks](docs/hooks.md), and import of your Claude Code and Codex conversations. |
| **Good for scripts** | JSON output, limits for turns and cost, and [clear exit codes](docs/commands.md#exit-codes). |

## Documentation

| Start here | Go deeper | Reference |
| --- | --- | --- |
| [Installation](docs/installation.md) | [Features](docs/features.md) | [Commands](docs/commands.md) |
| [Providers](docs/providers.md) | [Usage and limits](docs/features.md#usage) | [Configuration](docs/configuration.md) |
| [Permissions and safety](docs/permissions-and-safety.md) | [Skills](docs/skills.md) | [Security model](docs/security-model.md) |
| [Coming from opencode](docs/migration-from-opencode.md) | [Hooks](docs/hooks.md) | [Privacy](docs/privacy.md) |
| [GitHub Actions](docs/github-action.md) | [Appearance](docs/appearance.md) | [Development](docs/development.md) |

Something isn't working? Run `yukioshi doctor`. It checks your installation and says
how to fix what it finds. Please report security problems privately, as described in
[SECURITY.md](SECURITY.md).

## License

YukiOshi Code is proprietary, closed-source software: © 2026
[YukiOshi](https://yukioshi.com), all rights reserved. You may install and use the
official releases. The source code is public for a limited testing period only and may
not be copied, changed or redistributed. See [LICENSE](LICENSE).

It is built on [opencode](https://github.com/anomalyco/opencode), with parts from
[Kilo Code](https://github.com/Kilo-Org/kilocode) and other open-source projects. Those
parts keep their own licenses, listed in [NOTICE.md](NOTICE.md) and
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

<sub>Claude Code, Codex, Gemini and other names belong to their owners. YukiOshi is not
affiliated with them.</sub>
