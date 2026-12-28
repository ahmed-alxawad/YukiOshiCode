# Security model

This page says what YukiOshi Code trusts, what it checks, and where the
protections stop. The details of each control are in
[Permissions and safety](permissions-and-safety.md). To report a problem, see
[SECURITY.md](../SECURITY.md).

## What is trusted and what is not

- **You and your global config** are trusted. Hooks, webhooks and settings in
  `~/.config/yukioshi/yukioshi.json` always apply.
- **The model is not trusted.** It proposes commands and edits; the permission
  system decides whether they run.
- **Repository content is not trusted.** Files, project config and prompts from
  a repository can try to steer the model. A repository's config is limited
  until you run `yukioshi trust .`.
- **MCP server output is not trusted.** You configure the servers; what they
  return is masked and the server cannot extend its reach (see below).
- **The release host (GitHub) is trusted** for updates. See
  [the updater](#the-automatic-updater).

## Permission modes

| Mode       | What it really does |
| ---------- | ------------------- |
| `manual`   | Asks for anything your rules do not explicitly allow. Default. |
| `auto`     | Approves low-risk actions (reading, searching); asks for the rest. |
| `auto-all` | Approves everything that is not denied by a rule or hard-blocked. `--auto` is a shortcut for it. |
| `plan`     | Read-only. Edits, shell commands, URL fetches, skills and subagents are refused, even if an `allow` rule matches. Subagents inherit it. |
| `review`   | For unattended runs. A small model approves or refuses each action that is not low-risk, even when rules allow it. No clear answer means refused when nobody is there. |

`auto` and `auto-all` only change how prompts are answered; they do not change
actions your rules already allow. A `deny` rule always wins. Triggers
(`POST /trigger`) accept only `review` and `plan`. A schedule is different: a
scheduled job with `auto` set runs in `auto-all`, so set `review` on
unattended jobs. The review model can be wrong or be misled by what it reads.

## Hard blocks

Refused in every mode, whatever the rules say: file tools reading or writing
secret files (`.env`, SSH keys, `.npmrc`, credentials, anything under `.git`,
`.ssh`, `.gnupg`, `.aws`, `.kube`, and similar) or YukiOshi's own global
config, trust store and sign-ins (`~/.config/yukioshi`, except its skills,
`project-trust.json`, `auth.json`), shell commands writing those protected
paths outside the project (a redirect, `tee`, `cp`, `mv` and the like), and a
short list of
catastrophic shell patterns (recursive delete of `/` or `~`, disk overwrite,
fork bombs, force-push or deletion of `main`, shutdown, download-to-shell
pipes). This is a backstop. The shell can still read files the file tools
refuse, such as `cat .env`.

## Repository trust

Until you run `yukioshi trust .`, a repository cannot add hooks (including HTTP
hooks), plugins, MCP servers (local or remote), webhooks, or custom endpoints and headers
for existing providers, and cannot turn formatters or LSP servers on (it may
turn off ones your global config turned on). Even when your global config turns
them on, a built-in formatter or LSP server that would run or load a program
from inside an untrusted repository (`vendor/bin/pint`,
`node_modules/typescript/lib/tsserver.js`, `node_modules/.bin/*`, a `.venv`
interpreter) is skipped with a warning. Triggers, `audit`, `webfetch`, `learning`, `repo_map`,
`agent_sources` and the `shell` backend settings in a repository are always ignored, even when trusted.
Other settings can only make YukiOshi stricter: its `allow` rules, a higher
spending limit, turning off redaction, or turning off or widening the sandbox
are ignored. Also dropped until trusted: the `shell` setting, enabling `architect`, delegate agents,
browser, remote skills and instructions, instructions pointing outside the
project, commands that run shell snippets or attach outside files, unknown
providers, and provider `baseURL`, keys and npm packages. Trust is tied to
a SHA-256 fingerprint of the `hooks`, `plugin`, `mcp`, `lsp`, `formatter`,
`architect` and `permission` configuration, the files under `.yukioshi/` and
`.opencode/`, and the scripts they point to, so a `git pull` that changes
any of it makes the repository untrusted again. Skills from a repository are
prefixed `project:`.

Automatic verification after a turn (the test, lint and type-check commands that YukiOshi finds
itself, including `cargo`, `go` and `pytest`) starts nothing in an untrusted repository. Run
`yukioshi trust` in the repository's folder to let it run. Commands you or an agent type in the
shell are not affected.

## OS sandbox

On by default on Linux (bubblewrap) and macOS (`sandbox-exec`) where it can
start, off on Windows until `sandbox.enabled` is true. Writes are limited to the
project, a few YukiOshi folders, package download caches and `writablePaths`;
git config and hooks, YukiOshi's configuration, state, credentials and programs
stay read-only, and private keys and sign-in data are hidden. `"network": "deny"`
cuts the network (default `allow`). With `sandbox.enabled: true` commands are
refused when the sandbox cannot run.

On Windows a helper program limits writing only: nothing is hidden, git hooks
and config are not protected and the network cannot be blocked
([Windows](permissions-and-safety.md#windows)). The new option
`"windows": "appcontainer"` closes sign-in data and can block the network; it is
not yet proven on a real PC.

The sandbox does not limit reading elsewhere. Commands receive YukiOshi's
environment, including API keys. Hooks, local MCP servers, language servers,
formatters and webhooks run outside it. There is no memory or process limit.

## Webfetch and private addresses

`webfetch` resolves the host and inspects every address (loopback, private,
link-local, and so on), then connects only to those addresses and re-checks
redirects. A private target asks even when rules or a saved "always" allow
`webfetch`, and the modes `auto`, `auto-all` and `review` do not answer that
prompt. Unattended runs (`yukioshi run` without `--mini`, schedules, triggers)
refuse such fetches. Only `"webfetch": { "allow_private": true }` in the global
config skips the prompt; a project config cannot set it.

Remote MCP servers from a project config, or added at runtime, get the same
address check before every request and redirect hop: one that resolves to a
loopback, private or link-local address is not contacted. Servers your global
config lists (same name and URL) are yours and may be local, unless you set
`"allowPrivateAddress": false` on them.

## HTTP hooks

An HTTP hook is not sent to loopback, private, link-local or reserved
addresses unless the global config lists a hook with the same event and URL
and `allowPrivateAddress: true` (it has no effect in a project config). A repository can only add an HTTP hook
after you trust it. Credentials are written as `$NAME` in `headers` and must be
listed in `allowedEnvVars`; nothing else from the environment is read. The
sent JSON is secret-masked and warnings show only scheme and host.

## Secret redaction

On by default (`redact.enabled`). Known token formats (AWS, GitHub, OpenAI,
Anthropic, Google, Slack, Stripe live keys, private keys, JWTs, and
`password=`/`secret=`/`token=` assignments) plus your configured provider
keys and long `Bearer` tokens are masked in tool results and logs. Also masked: URL passwords, `--token`-style
CLI flags, AWS secret keys. The places are listed on the
[permissions page](permissions-and-safety.md#secret-redaction): tool results,
prompts, memory and skills, stored errors, audit entries and webhook details. Redaction is
pattern based: a secret in an unusual format is not recognised. Add your own
with `redact.patterns`. Implementation: `packages/core/src/redact.ts`.

## MCP environment isolation

A local MCP server receives only a short list of variables (`PATH`, `HOME`,
`USER`, `LANG`, `LC_*`, `TERM`, `TMPDIR`, `SHELL`, proxy variables) unless you
set `environment` or `inherit_env: true`. Remote servers must use `http(s)`,
and redirects to a different origin are refused so headers do not leak. Tool
names that collide with built-in tools are skipped.

## The automatic updater

At most once a day, compiled release builds check for a newer version (GitHub
for script installs). For script installs, newer minor and patch releases are
downloaded in the background, checked against the release's `SHA256SUMS`,
test-started with `--version`, and swapped in, keeping `yukioshi.old`. Major
releases and pre-releases are never installed automatically. It can be turned off with
`"autoupdate": false` or `YUKIOSHI_DISABLE_AUTOUPDATE=1`, and is skipped when
`CI` is set.

Plainly: `SHA256SUMS` comes from the same host as the binary, and the release
is not signed. The checksum detects a corrupted download, not a compromised
release host or repository account on its own. Releases can also carry an Ed25519
signature, `SHA256SUMS.sig`. When a release public key is built into the binary
(`packages/cli/src/services/release-key.ts`), the updater and `yukioshi upgrade` verify
`SHA256SUMS` against it and refuse the update, keeping the current binary, if
the signature is invalid. A release with no `.sig` is installed with a warning
unless it is at or above the `SIGNING_REQUIRED_FROM` version. With no key built
in (the current state: `RELEASE_PUBLIC_KEY` is empty, marked
`[TBD owner: release public key]`), no signature is checked, even if a release
carries one; only the checksum is verified. Only the background updater verifies
the signature. `yukioshi upgrade` on a script install runs the shell installer
(`install`), which checks the checksum only.

## Child programs and their environment

Programs YukiOshi starts on its own get their environment from one helper; the
few that build theirs elsewhere (the sandbox launcher, the shell tool, the server
itself) are listed with a reason in the coverage test. YukiOshi's own password and sign-in variables (`YUKIOSHI_PASSWORD`,
`YUKIOSHI_SERVER_PASSWORD`, `YUKIOSHI_AUTH_CONTENT`, `YUKIOSHI_API_KEY`) and the
names in `YUKIOSHI_SHELL_HIDE_ENV` are removed from it. Your other variables are
passed as before. The rule for an untrusted project is stated in "Repository
trust": its own programs (scripts, binaries inside the project) wait until you
run `yukioshi trust`.

Programs that run outside the OS sandbox:

- The server and its terminals (`Pty`), including the shell that opens a terminal.
- Formatters, hooks, local MCP servers, language servers and their installers,
  verification commands, slash-command shell parts, graphify and the Claude agent CLI.
- Internal git calls (status, diff, snapshots, checkpoints, project scans).
- The worktree start command, which is the project's own script. It runs only
  once the clone it comes from is trusted, and it gets the environment above.
- Session shell commands the user types themselves (`SessionShell.start`). Commands
  that an agent or a schedule starts are sandboxed as the shell tool does (below).
- The `ripgrep` binary, `az` (Azure sign-in), the keychain and scheduler tools.

Git calls YukiOshi makes itself never prompt for a credential and never wait for
input; stored credentials still work. Commands that you or an agent type are
not changed by this.

Automation shell actions run in the OS sandbox of their project, judged at each
run with the same settings as the shell tool. The approval given when the
automation is created does not waive the sandbox. If the sandbox is required but
cannot start, the run does not start and its result says why. An automation has
no way to ask for a run outside the sandbox.

## Shell backends

`shell_options.backend` docker or ssh is chosen only in the global config. Docker: no network by default, only the project mounted at `/work` (it is writable, so the container can change project files), host environment filtered like MCP servers, no privileged flags. Ssh: BatchMode, strict host-key checking, command single-quoted; the remote host is trusted with whatever the account can do and is not confined. Not protected: the docker daemon itself (anyone who can run docker is root-equivalent on the host), and file edits made by the agent's local tools never go through the container or ssh. The OS sandbox is not applied to these backends.

## What is NOT protected

- **A malicious or misled model with `auto-all`** (or `allow` rules for `bash`)
  can run any command your user can, within only the hard blocks.
- **A user who sets `auto-all`** has chosen to approve everything not denied.
- **Where the sandbox cannot start** or is turned off, shell commands run
  unconfined. With the network allowed it does not stop sending out what a
  command can read.
- **On Windows** the sandbox is off by default and limits writing only: commands
  can read your files, sign-in files included (unless the new
  [AppContainer option](permissions-and-safety.md#the-appcontainer-option-new) is chosen).
- **A compromised release host** (GitHub account, release assets and their
  `SHA256SUMS`) could ship a malicious update unless a release key is built in and the
  signature is required (see above); the shell installer never checks it.
- **Trusted repositories** run their hooks, plugins and MCP servers with your
  privileges, and are outside the sandbox.
- **Redaction misses** secrets in formats it does not know.
- **Child processes after SIGKILL.** YukiOshi stops registered children on
  SIGTERM and SIGHUP (and on SIGINT when no interactive screen handles it),
  and sends SIGKILL to any still alive at exit, but a process killed with SIGKILL, a crash or a
  power loss cannot run that cleanup, so children may be left running.
- **Review mode** relies on a model's judgment, which can be wrong.
- **A server password others can read** on a shared machine: `yukioshi serve`
  prints the random password it makes; set `YUKIOSHI_SERVER_PASSWORD` if that
  output is shared.
