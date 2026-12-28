# Permissions and safety

YukiOshi runs commands and edits files that a model proposes, so it gives you
several layers of control. From the most flexible to the strictest:

1. [Permission modes and rules](#permission-modes): what it may do without asking
2. [Repository trust](#repository-trust): whether a repository's own commands run
3. [The OS sandbox](#os-sandbox): where shell commands and edits can write
4. [Hard blocks](#hard-blocks): what is refused no matter what

Credentials are kept in your [OS keychain](#credentials).

## Permission modes

Every tool call (editing a file, running a command, fetching a URL, loading a
skill, …) is checked against your rules and the session's mode.

| Mode       | What happens                                                                |
| ---------- | --------------------------------------------------------------------------- |
| `manual`   | follows your rules (the default); the default rules allow most actions in the project |
| `auto`     | approves low-risk actions such as reading and searching; asks for the rest  |
| `auto-all` | approves everything that is not explicitly denied or hard-blocked           |
| `plan`     | allows only low-risk actions, for exploring and planning                    |
| `review`   | for unattended runs: a small model approves or refuses each action that is not low-risk |

In the terminal UI, open the command palette (`ctrl+p`) and choose **Cycle
permission mode**. With `yukioshi run`, pass `--mode manual|auto|auto-all|plan|review`.
`--auto` is a shortcut for `auto-all`.

The default rules allow most actions; YukiOshi still asks before reading
`.env` files or working outside the project, for example. Set rules (below)
for what you want to approve yourself, such as `"edit": "ask"` and
`"bash": "ask"`.

### Plan mode

Plan mode enforces strict read-only execution across all tools, subagents, and entry points:

- **Strict read-only enforcement**: The agent may only perform low-risk actions (reading files, listing directories, codebase search, and read-only inspection). Any attempt to edit files, write new files, execute shell commands, fetch web URLs, load skills, delegate via ACP, or start subagents is refused unconditionally. Configured `allow` rules never override this restriction. When a tool call is refused, the agent is informed: *"Plan mode refused this tool call: plan mode only allows read-only actions. Keep planning with read-only tools, or ask the user to leave plan mode."*
- **Subagent inheritance**: A subagent session never escapes plan mode. If a parent session or any ancestor session in the tree is in plan mode, the subagent inherits plan mode unconditionally (`inheritsPlan`). Subagents cannot bypass read-only limits or lift plan mode independently.
- **Universal entry points**: Plan mode is enforced identically across every entry point: the terminal UI (mode cycling via `Ctrl+P` or `shift+tab`), the CLI (`yukioshi run --mode plan`), the HTTP API (`/permission/mode`), the Agent Client Protocol (ACP), and the headless server trigger endpoint (`POST /trigger` with `"mode": "plan"`).
- **Session synchronization**: Leaving plan mode (by selecting another mode in the terminal UI or updating the session mode via the API) lifts the restriction for the session and its active subagents. In the terminal UI, the mode is synchronized with the server when sending each message; if the mode change cannot be committed to the server, the message is not sent.
`auto` and `auto-all` only decide how approval prompts are answered, so they do
not change actions your rules already allow.

### Review mode

`review` is for runs no one watches: `yukioshi run --mode review` and
scheduled jobs added with `yukioshi schedule add … --review`. Each action that
is not low-risk (commands, edits, fetching URLs, subagents, and so on) goes to
the session's small model together with your request, even when your rules
allow it. The model allows it, or refuses it with a reason that the agent sees
so it can take another way. Reading and searching are not reviewed.

- Hard blocks and `deny` rules apply first; the reviewer never overrides them.
- If the reviewer gives no clear answer, the action is left to a person,
  which in `yukioshi run` and scheduled jobs means it is refused.
- Each reviewed action is one small-model call. Projects cannot change the
  reviewer's instructions.
- A refusal that ends the turn pauses a running goal, so
  `yukioshi run --command goal` exits with 3 (see
  [exit codes](commands.md#exit-codes)); this is what happens when the
  reviewer gives no clear answer. When the reviewer refuses an action and the
  agent takes another way, the goal keeps going.
- A model can be wrong or be misled by what it reads, so keep the sandbox on
  and use `plan` where no changes are needed. The mode is not in the terminal
  UI's cycle.

## Rules

Rules in `yukioshi.json` take precedence over the `auto` and `auto-all`
modes, while `plan` and `review` also hold for actions the rules allow; a
`deny` rule always wins. Each tool takes `allow`, `ask`, or `deny`, or a set of
patterns:

```json
{
  "permission": {
    "edit": "ask",
    "bash": { "*": "ask", "git push *": "deny", "npm test": "allow" },
    "webfetch": "allow",
    "skill": "ask"
  }
}
```

Patterns are checked in order and **the last match wins**, so put the catch-all
`*` first and the specific patterns after it. Agents can carry their own
`permission` block in their `agent` entry. Browser automation tools (`browser_browser_navigate`,
`browser_browser_snapshot`, `browser_browser_click`, and other tools provided by the `browser` MCP server)
follow the permission rules like other MCP tools (for example, `"browser_browser_*": "ask"`).
YukiOshi's own browser control (`browser_control` in configuration) asks under the permission action `browser_control`: a `browser` deny or ask rule you wrote also applies to it, but an allow for `browser` does not, and plugin rules never do.
Reading a page (navigate, snapshot, find, console messages) is allowed in build, goal, research and reasoning modes. Auto mode only routes each message to one of them, so it denies the browser tools as it denies the other tools. Acting on a page asks, and plan mode hides all browser tools. The browser server refuses loopback, private and link-local addresses written as numbers or as `localhost`, unless `browser.allow_private` is true. It does not catch a public name that resolves to a private address, and unlike webfetch it asks nothing for such an address. See [Browser automation](features.md#browser-automation).

### Rules on one MCP parameter

A `deny` or `ask` rule can name one top-level parameter of an MCP tool call in its resource, as `<parameter>:<pattern>`:

```json
{
  "permission": {
    "github_create_issue": { "*": "ask", "repo:acme*": "deny" }
  }
}
```

The call is refused when its `repo` argument matches `acme*`, and asks when it matches an `ask` pattern. The parameter name and a value ignore letter case, and a value ignores surrounding spaces; a list matches when one of its items does, and an object or `null` is matched by its JSON text, so the rule still applies to them. A `*` or `:` inside an argument value is matched as an ordinary character. A parameter rule only tightens: it never makes a call that the other rules refuse or ask about pass, and a `deny` always wins. The `allow` form is not applied to parameters yet, so an `allow` on a parameter changes nothing and the call still asks as before. Rules whose resource has no `:` (such as `"*"`) work as they did before.

## Repository trust

A repository can contain configuration that makes YukiOshi run programs or send
data elsewhere: hooks, server and TUI plugins, browser automation, MCP servers (local or remote, which
are contacted as soon as the project opens), custom LSP and formatter commands, agents to delegate to,
architect mode, webhooks, enterprise and auto-sharing, remote skills and instructions URLs, and custom commands
whose template runs shell commands (`!`…``, which would run when you use the
command, even one named like a built-in such as `/init`).

Crucially, an untrusted repository cannot change where your model requests go or
what credentials accompany them. Until you trust a repository:
- Custom endpoints and headers on existing providers (such as `provider.<id>.api`,
  `provider.<id>.options.baseURL`, `options.headers`, and API keys) are ignored,
  and the global or default provider endpoint is used.
- Providers defined only by the project (that do not exist globally or in models.dev)
  are ignored entirely, because their address is the whole point of them. Local-model
  projects (such as Ollama, vLLM, or LM Studio) need `yukioshi trust .` once.

- A repository's settings can make YukiOshi stricter but never looser: its `allow`
  permission rules, a higher spending limit than yours, turning off or
  allow-listing secret redaction, turning the sandbox off or widening it,
  provider `npm` packages, `shell` (the program every command runs in), turning
  `snapshot` (undo) off, `references` (other repositories to fetch), and
  instruction files outside the project (absolute, `~` or `..` paths) are ignored.
- A repository cannot turn formatters or LSP servers on (`formatter`/`lsp` set to
  `true` or to per-language entries); it can only turn off ones your global config
  turned on. When your global config turns them on, a built-in formatter or LSP
  server that would run or load a program from inside the repository (such as
  `vendor/bin/pint`, `node_modules/typescript/lib/tsserver.js` or
  `node_modules/.bin/*`) is skipped, and the log says why.

YukiOshi loads safe settings (model names, limits, timeouts, local skills) but uses
none of the restricted or executable features, and reports each skipped entry.

```bash
yukioshi trust .            # trust the repository you are in
yukioshi trust . --status   # check
yukioshi trust . --revoke   # take trust back
```

Trust is stored outside the repository and is tied to its content: YukiOshi
records a fingerprint of the executable configuration (the `hooks`, `plugin`,
`mcp`, `lsp`, `formatter`, `architect`, and `permission` settings, the files under `.yukioshi/` and
`.opencode/`, the executable frontmatter of agent files, and the scripts those
settings point to). If any of that changes,
for example after a `git pull` or when you review a pull request with
`yukioshi pr`, the repository becomes untrusted again and `--status` reports
that it changed. Review the change, then run `yukioshi trust .` again. Editing
ordinary settings such as `model` does not affect trust.

Skills from a repository are always available, but under a `project:` prefix
(for example `project:deploy`), so a repository cannot replace a built-in or
personal skill.

## OS sandbox

Shell commands the model starts run inside a sandbox of the operating system by
default on Linux (bubblewrap, the `bubblewrap` package) and macOS
(`sandbox-exec`). YukiOshi finds out by starting it once in your project. On
Windows it is off until you turn it on (see [Windows](#windows)).

| `sandbox.enabled` | Where the sandbox starts | Where it cannot start |
| --- | --- | --- |
| not set (default, Linux and macOS) | commands run inside it | commands run under the permission rules only, with one notice per session that names the fix |
| `true` | commands run inside it | commands are refused |
| `false` | commands run without it | commands run without it |

A project you have not trusted can only make this stricter. With a docker or
ssh shell backend the default does not apply.

```json
{ "sandbox": { "network": "deny", "writablePaths": ["~/.cache/my-tool"] } }
```

Inside the sandbox on Linux and macOS:

- **Writable:** the project, YukiOshi's temporary, log and checkout folders
  (`$TMPDIR` points to the first; the rest of `/tmp` is read-only),
  `writablePaths`, and the download caches of package managers, never folders
  programs are started from. Entries of `writablePaths` may start with `~`;
  relative entries are resolved from the project root.
- **Git:** `.git` is writable, so committing, stashing and branching work.
  Config files and hooks are read-only. Commands that write the config
  (`git remote add`, `git push -u`) need to run outside the sandbox.
- **Hidden:** private keys and sign-in data such as `~/.ssh`, `~/.aws`,
  `~/.gnupg`, browser profiles and YukiOshi's credential files.
- **Read-only although they are YukiOshi's:** configuration, data, state
  (project trust, audit log, schedules) and installed binaries, so a command
  cannot turn the sandbox off or approve itself.
- **Network:** allowed by default; `"network": "deny"` cuts it.

With `sandbox.enabled: true`, the file tools (`edit`, `write`, `apply_patch`)
are held to the same write boundary, and may not write into `.git` at all.

### Running one command outside the sandbox

Some commands need more, `git push` over SSH for example. The model can ask to
run one command outside the sandbox and has to give a reason (permission
`sandbox_escape`). It always asks you: no mode, rule or saved approval answers
it, and plan mode refuses it.

### Plan, Reasoning and Research mode

A shell command of these modes, and of their subagents, must not sign in to
YukiOshi's local server. Inside the sandbox on Linux and macOS the folders that
hold the server login are hidden from it. Where a command would run without
such a sandbox (turned off or unavailable, a docker or ssh backend, Windows),
every shell command asks you, whatever the permission mode or your allow rules
say; deny rules and hard blocks still come first. A run where nobody can answer
refuses the command: turn on the sandbox or use Build mode.


| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Backend | bubblewrap | `sandbox-exec` | `yukioshi-sandbox-windows.exe` |
| On by default | yes, where it starts | yes, where it starts | no |
| Writes limited | yes | yes | yes |
| Private keys and sign-in data hidden | yes | yes | no |
| Git hooks and config read-only | yes | yes | no |
| `"network": "deny"` | yes | yes | no, commands are refused |

The Windows column is the default. With the
[AppContainer option](#the-appcontainer-option-new), sign-in data is closed, git
hooks and config are read-only and `"network": "deny"` blocks the network.

`yukioshi debug sandbox` (or `--format json`) and `yukioshi doctor` show what
applies on your machine.

### Windows

Turn it on with `"sandbox": { "enabled": true }` in your config. The sandbox runs
a command with your own account at low integrity: Windows then refuses changes
outside the folders it may write. Those are the project, YukiOshi's temporary
folder (`%TEMP%` points there), its repository checkouts and your
`writablePaths`. No administrator rights are needed.

There are two ways to run a command there. This section starts with the default,
low integrity; the second is the [AppContainer](#the-appcontainer-option-new).

**By default it limits writing only.** Commands can read everything you can, private keys and
sign-in data included, and use the network. `"network": "deny"` refuses commands
instead of running them with the network open.

While YukiOshi is open:

- Programs in the project folder run restricted, also when you start them
  yourself, and may behave oddly until you close YukiOshi.
- Git hooks and `.git/config` in the project can be changed by a command.
- Other programs that run at low integrity can write to the project folder.
- Git's `sh`, so git hooks and Git Bash, fails inside the sandbox while another
  MSYS program (a Git Bash window) runs outside it. Set `"shell"` to `"pwsh"`
  if that happens.

Also:

- Folders that Windows itself leaves open to restricted programs stay writable,
  such as `AppData\LocalLow`.
- Sandboxed commands of sessions running at the same time can change each other's
  folders and processes.
- Background processes end when the command ends, and `.bat` and `.cmd` files
  need `cmd.exe /c`.
- Folders on network drives, FAT or exFAT volumes, whole drives and links cannot
  be writable folders.
- A command can write to network shares you may write to.
- bun and pnpm hard-link installed files to a cache all projects share. A
  command can change such a file there too if it was installed before, outside
  the sandbox.

YukiOshi removes the restriction from the folders when it ends, and at the next
start after a crash. To do it by hand, run
`yukioshi-sandbox-windows.exe --release` from the folder YukiOshi is installed
in.

#### The AppContainer option (new)

```json
{ "sandbox": { "windows": "appcontainer" } }
```

New, and **not yet proven on a real Windows PC**: the plan it makes is tested on
Linux, the Windows calls are those background agent jobs already use, and the
tests for commands run only on Windows CI. `"low-integrity"` (or no value) keeps
the behaviour above.

Each command runs in a Windows AppContainer, which also turns the sandbox on. No
administrator rights are needed. The file tools are held to the write limits
only when you also set `"enabled": true`.

- **Read:** only the folders below and what Windows opens to every app (the
  system and program folders). The rest of your profile, private keys and
  sign-in data included, cannot be read. Environment variables, API keys among
  them, are still passed to the command.
- **Writable:** the project, YukiOshi's temporary and checkout folders and your
  `writablePaths`.
- **Also readable:** your `readablePaths`, and the folders of your `PATH` that
  lie in your user profile. A tool that keeps files elsewhere, such as rustup's
  toolchains or bun's modules, needs its folder in `readablePaths`.
- **Protected:** git config and hooks that exist, and sign-in folders inside a
  writable folder. A missing hooks or config file can still be created.
- **Network:** `"network": "deny"` really blocks it. `allow` gives internet
  access only: `localhost` and your local network stay closed.

It never falls back to low integrity. A command it cannot run safely is refused
with the reason: for example a writable folder that is your whole profile, a
link, a network drive, or a `.bat` file without `cmd.exe /c`. A project config
may choose `appcontainer`, never turn it off.

Known limits:

- **Git Bash and other MSYS programs may not start in an AppContainer.** Set
  `"shell"` to `"pwsh"`.
- While a command runs, entries are added to the access lists of the folders it
  may see, and taken away when it ends. In a large project this takes time on
  every command.
- A command that is stopped or times out leaves its entries behind, and can
  leave inheritance off on a protected path such as `.git\config`. The next
  AppContainer command, or the next start of YukiOshi, takes them back.
- With several commands or sessions at once on one project, a protected path can
  keep inheritance off until all of them have ended.
- A folder whose permissions you may not change (owned by an administrator)
  cannot be listed, and the command is refused.
- Without administrator rights, Windows does not let YukiOshi open `C:\Users`
  to the sandbox, so a PowerShell that a command or an agent starts by itself may
  begin in `C:\`. The PowerShell that runs your command is moved to the project.

### What the sandbox does not do

- Other files your user can read stay readable, and commands receive
  YukiOshi's environment variables, including API keys. With the network
  allowed they can send what they read anywhere.
- Only shell commands are sandboxed. Hooks, local MCP servers, language
  servers, formatters and webhooks run outside it.
- On Linux, with the network allowed a command shares the host's network,
  including abstract sockets.
- In a folder without a Git repository, a command or a background agent can
  create one, with its own hooks and settings. Git runs those outside the
  sandbox the next time you use it there. Look at `.git/config` and
  `.git/hooks` first, or run `git init` yourself before you start an agent:
  in an existing repository they are read-only (not on Windows).

## MCP servers

You configure MCP servers, but what they return is not trusted. YukiOshi
applies these checks:

- A remote server URL must start with `http://` or `https://`. Other schemes
  (such as `file:`) are refused and the server is reported as failed. A
  non-local `http://` URL is allowed but logged as a warning, because headers
  and tokens go out unencrypted. `localhost`, `*.localhost`, `127.x.x.x`, and
  `::1` do not trigger the warning.
- A remote server cannot send your configured headers elsewhere. YukiOshi
  follows its redirects (up to five) only within the original origin and
  refuses a redirect to a different origin.
- A local stdio server receives only `PATH`, `HOME`, `USER`, `LANG`, `LC_*`,
  `TERM`, `TMPDIR`, `SHELL`, and standard proxy variables by default. Windows
  servers also receive `SystemRoot`, `PATHEXT`, `COMSPEC`, `USERPROFILE`, and
  `APPDATA`. Credentials and unrelated variables are not inherited unless you
  explicitly set `environment` (or its `env` alias), or set `inherit_env: true`.
- A tool is named `<server>_<tool>`. A tool whose name matches a built-in tool
  (a server `apply` with a tool `patch` would match `apply_patch`) or
  `tool_search` is skipped and logged. If two tools get the same name after
  sanitizing, the server that sorts first by name keeps it and the later tool
  is skipped.
- A tool call that keeps reporting progress is stopped after 30 minutes. The
  per-call timeout otherwise restarts on each progress message.
- Tool results and error messages are masked as described under
  [secret redaction](#secret-redaction) before they are shortened, saved, or
  shown to the model. The full text that is written to a file when a long
  result is cut off is masked too.
- A server's instructions are put in the system prompt inside
  `<mcp_instructions>` and `<server>` elements. Text in them that looks like an
  opening or closing `<server` or `<mcp_instructions` tag is altered, so the
  server cannot close the wrapper and continue as prompt text.

## Webfetch and private network protection

What `webfetch` does:

- **Address inspection**: before connecting, YukiOshi resolves the hostname and checks every address: loopback, unspecified, private IPv4 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), link-local, IPv6 loopback and unique-local, IPv4-mapped IPv6, and unusual numeric encodings.
- **DNS pinning**: the transport connects only to the addresses that were inspected, and each redirect is inspected again.
- **Mandatory prompt**: a private target asks even when your rules (or a saved "always") allow `webfetch`; the prompt names the resolved addresses and its answer cannot be saved as "always". The auto, auto-all and review permission modes do not answer it either. Only `"webfetch": { "allow_private": true }` in your global config skips the prompt; a project-level config cannot set it (it is stripped on load).
- **Unattended refusal**: `yukioshi run` without `--mini`, scheduled runs and `serve` triggers have no one to answer the prompt, so a private-address fetch is refused before any connection is made. The refusal message tells the model the resolved addresses and how private fetches can be allowed globally.
- **Remote MCP servers**: every remote MCP URL, from any config, gets the same address check before each request and redirect hop. A server your global config lists (same name and URL) is yours and may be on a loopback, private or local address (`"allowPrivateAddress": false` refuses that). A server from a project config, or one added at runtime, is not contacted when it resolves to such an address; a project config cannot opt itself in.

## Hard blocks

These are refused in every mode and cannot be overridden by any rule. They are
a backstop against obvious disasters, not a replacement for the sandbox and
your rules.

**File tools** (`read`, `edit`, `write`, `apply_patch`) refuse secret files:

- `.env` and `.env.*`, except templates ending in `.example`, `.sample`,
  `.template`, or `.dist`;
- SSH keys, `.npmrc`, `.netrc`, credentials files, certificates, and key files;
- anything under `.git`, `.ssh`, `.gnupg`, `.aws`, or `.kube`;
- Google Cloud sign-in files (`application_default_credentials.json` and
  gcloud's stored credentials);
- shell startup files such as `~/.bashrc`, `~/.zshrc`, and `~/.profile` when
  they are outside the project;
- YukiOshi's own global config (`~/.config/yukioshi`, except its `skills`), its
  trust store (`project-trust.json`) and its sign-ins (`auth.json`), so the agent
  cannot rewrite your rules or trust a repository for you. `yukioshi trust` run by
  you is unaffected.

**Shell commands** that write one of these protected paths outside the project
(a `>` redirect, `tee`, `cp`, `mv`, `touch`, `rm` and the like) are refused too.
Otherwise shell commands are refused only for catastrophic patterns: recursive
deletion of `/`, `~`, `$HOME`, `*`, or `.`; formatting or overwriting a disk;
fork bombs; force-pushing or deleting `main`, `master`, or `trunk`; and running
`shutdown`, `reboot`, `halt`, or `poweroff`. Ordinary commands that merely
mention those words, such as `grep -rn shutdown src`, are allowed.

The same hard blocks cover download-to-shell pipelines (`curl`/`wget` into
`sh`/`bash`), recursive chmod of catastrophic roots, `find -delete` and
`find -exec rm`, destructive `xargs rm`/`timeout rm` wrappers targeting a
catastrophic path, and attempts to remove `..` or its parent path. They also see
through `eval`, `su -c`, `doas`, `busybox` and `bash -c --`, and refuse
`rm -rf "$DIR"/*` when `DIR` is not guarded: if it is empty that is `rm -rf /*`,
so write `${DIR:?}/*` instead. A force-push with no branch named is not
refused, because the current branch is not known when the command is checked.

**What the check of shell commands does, and what it does not.** Before a shell
command runs, YukiOshi reads the command text and refuses it when it names a
protected path: as a file, as a redirect, as the value of an option that reads a
file (`grep -f`, `curl -d @file`, `tar -T`), behind a wrapper such as `sudo`,
`timeout` or `xargs`, inside `sh -c`, `eval` or `find -exec`, through a link, or
below a folder that a command searches or copies (`grep -r`, `rg`, `find`,
`cp -r`); `.git` and `node_modules` folders are not searched, and a `.env` file
below a searched folder asks a person instead of refusing. When the text cannot
be read this way, for example an unknown option of a wrapper, `sh -c "$CMD"`, or
PowerShell that runs more PowerShell, the command asks a person, and an
unattended run refuses it. The check does not read script files: `sh build.sh`,
`source lib.sh` or `./tool` run whatever the file says, and a Python or Node
program can reach the same files without a shell at all. The sandbox is the
barrier there, and it limits writing, not reading (see
[OS sandbox](#os-sandbox)). Without the sandbox only this check and your
permission rules remain.

`YUKIOSHI_SHELL_HIDE_ENV` lists environment variables, separated by commas, that
shell commands do not receive.

## Credentials

API keys and sign-in tokens are stored in your operating system's keychain:

| System  | Store                                          |
| ------- | ---------------------------------------------- |
| macOS   | Keychain (`security`)                          |
| Linux   | Secret Service, such as GNOME Keyring or KWallet (`secret-tool`) |
| Windows | DPAPI, protected for your user account         |

Secrets are passed to those tools on standard input, never as command-line
arguments. Where no keychain is available (for example on a server without a
desktop session), YukiOshi falls back to a file only your user can read. Set
`YUKIOSHI_DISABLE_KEYCHAIN=1` to always use that file.

On Linux and macOS the data directory (session database, logs, and credential
files) is created with owner-only permissions (`0700`), and YukiOshi sets that
mode on an existing directory at start-up. Credential files are created with
mode `0600` from the start, so they are never readable by others, even briefly.

### Sign-in and OAuth timeouts

Sign-in requests and OAuth token exchanges enforce a 30-second request timeout (`30000` ms) to prevent network stalls. Interactive device-code flows (such as GitHub Copilot, OpenAI Codex, or Snowflake Cortex) poll for authorization with a 15-minute deadline (`900000` ms) before expiring.

## Secret redaction

YukiOshi masks unmistakable secrets before anything is sent to the model provider. Redaction is on by default (`redact: { enabled: true }`).

### What is masked
- **AWS access keys and secret keys**: `AKIA...`, `ASIA...`, and `aws_secret_access_key` / `AWS_SECRET_ACCESS_KEY` assignments (`[REDACTED:aws-key]`, `[REDACTED:aws-secret-key]`).
- **GitHub tokens**: `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, and `github_pat_` (`[REDACTED:github-token]`).
- **API keys**: OpenAI (`sk-`), Anthropic (`sk-ant-`), and Google (`AIza`) (`[REDACTED:openai-key]`, `[REDACTED:anthropic-key]`, `[REDACTED:google-key]`).
- **Slack tokens**: `xoxb-`, `xoxp-`, `xoxa-`, `xoxr-`, `xoxs-` (`[REDACTED:slack-token]`).
- **Stripe live keys**: `sk_live_`, `rk_live_` (`[REDACTED:stripe-key]`).
- **Private keys**: `-----BEGIN ... PRIVATE KEY-----` blocks (`[REDACTED:private-key]`).
- **JWTs**: JSON Web Tokens with standard headers (`[REDACTED:jwt]`).
- **Environment variables**: `password=`, `secret=`, `token=` assignments, and similar names containing `passwd`, `_pass`, `pwd`, `api_key`, `private_key` or `credential` (`[REDACTED:password]`, `[REDACTED:secret]`, `[REDACTED:token]`).
- **Passwords in URLs** (`scheme://user:password@host`) and `--token`-style command-line flags.
- **Quoted keys in JSON**: `"password": "..."`, `"api_key": "..."`, `"SecretAccessKey"`, `"SessionToken"` and similar; in hook, webhook and audit payloads any string under such a key is masked.
- **HTTP auth headers**: `Authorization: Basic/Bearer/Token ...` and `X-...-Key`, `X-...-Token`, `X-...-Secret` headers.
- **Command-line passwords**: `curl -u user:password`, `mysql -p<password>`, `sshpass -p`, `docker login -p`.
- **More token formats**: GitLab `glpat-`, Hugging Face `hf_`, npm `npm_`, SendGrid `SG.`, Slack app `xapp-`, Azure `AccountKey=`, and PGP private key blocks.

Normal code identifiers (such as `sk-` inside an unrelated word or Stripe test keys) are never matched.

### Where redaction applies
- **Tool results**: file contents read, grep results, bash output, webfetch, MCP tool responses, and delegate agent outputs before they are saved to session history or sent to the model.
- **User prompts**: secrets pasted or typed into prompts are masked before leaving the machine for the model; your local message history remains intact, and a notification warns that secrets were masked.
- **Persistent memory and skills**: secrets are masked before `memory_save` or `skill_save` writes them to disk.
- **File editing**: when the agent edits a file containing a secret, `edit` resolves the placeholders back to real secrets, ensuring `[REDACTED:...]` is never written back to your files.

### Provider keys

YukiOshi also remembers the API keys of the providers it uses (at least 8
characters). Where it scrubs text, those exact values are replaced with
`[REDACTED:provider-key]`, even when a key matches none of the formats above,
such as a key for a custom gateway. Any `Bearer <token>` of 16 or more
characters becomes `Bearer [REDACTED:bearer-token]`. A provider can echo the
`Authorization` header back in an error, so this applies to:
- the log files;
- errors stored with a session, and so also in exports and printed output;
- audit log entries and webhook details.

### Configuration

```jsonc
{
  "redact": {
    "enabled": true,
    // Values that should never be masked
    "allow": ["my-harmless-token"],
    // Additional custom regular expressions to mask
    "patterns": ["MY_CUSTOM_SECRET_[A-Za-z0-9]+"]
  }
}
```

## Background shell commands

When you turn on [background shell commands](features.md#background-shell-commands),
starting one asks the same permission as running that command in the foreground.
It is never approved on its own. The sandbox, environment and secret masking are
the same too. Reading a job, listing jobs and stopping a job are low-risk. Jobs
are limited in number, output size and lifetime, and the whole process group is
killed when the session ends.

## Audit log

A local record of what the agent did, for you or your team to review later. It
is off by default; turn it on in your own global config
(`~/.config/yukioshi/yukioshi.json` on Linux and macOS, or `%APPDATA%\yukioshi\yukioshi.json` on Windows):

```json
{ "audit": { "enabled": true } }
```

YukiOshi then appends one JSON line for each tool call, approval prompt, and
answer to `<state>/audit/<date>.jsonl` (`~/.local/state/yukioshi/audit/<date>.jsonl` on Linux and macOS, or `%LOCALAPPDATA%\yukioshi\audit\<date>.jsonl` on Windows):

```json
{"time":"2026-10-07T09:12:03.120Z","directory":"/home/me/app","event":"tool","session":"ses_…","tool":"bash","status":"completed","input":"npm test"}
{"time":"2026-10-07T09:12:09.481Z","directory":"/home/me/app","event":"permission.asked","session":"ses_…","permission":"bash","patterns":["git push"]}
{"time":"2026-10-07T09:12:15.002Z","directory":"/home/me/app","event":"permission.replied","session":"ses_…","reply":"reject"}
```

- A tool call is recorded with the part of its input that says what it did
  (the command, file, URL, or search pattern), shortened to 500 characters.
- Background shell jobs add `background_shell.start`, `background_shell.stop` and
  `background_shell.exit` lines.
- Secrets in what is recorded are masked, as for [redaction](#secret-redaction), including your provider keys.
- Only the global config counts: a project's own config cannot turn the log on
  or off.
- Nothing is sent anywhere. On Linux and macOS the audit directory and log files
  are created with owner-only file permissions (`0700` and `0600`), readable only by
  you; on Windows the files inherit the permissions of the user's profile folder
  (`%LOCALAPPDATA%`). YukiOshi keeps them until you delete them; `yukioshi uninstall`
  removes them along with other state files.

## The headless server

`yukioshi serve` takes a password from `YUKIOSHI_SERVER_PASSWORD` (and a user
name from `YUKIOSHI_SERVER_USERNAME`, which is `yukioshi` when not set; HTTP
basic auth). When no password is set, `serve` makes a random one for this run and
prints it (`server password ...`), so the server is never open without one.

- The username is `yukioshi`, or the one set in `YUKIOSHI_SERVER_USERNAME`; no other name is accepted.
- The password is compared in constant time (`crypto.timingSafeEqual`). The user name is compared first, so a
  request with a wrong user name is refused before the password is checked.
- A request other than `GET`, `HEAD`, or `OPTIONS` that carries an `Origin`
  header from a disallowed origin is refused with 403, with or without a
  password. Allowed origins are the server's own host, `localhost` and
  `127.0.0.1` on any port, YukiOshi's desktop app, `yukioshi.com` sites,
  and anything you pass with `--cors`. Clients that send
  no `Origin` header, such as the CLI, the SDK, or `curl`, are not affected.

## Triggers and unattended runs

The `POST /trigger` endpoint on `yukioshi serve` accepts HTTP requests to start unattended runs in designated directories. Because triggered runs may be invoked from external systems or webhook handlers, YukiOshi enforces strict security boundaries:

- **Token scope isolation**: The trigger bearer token provides access strictly to `POST /trigger`. It cannot authenticate any other endpoint on the server. Conversely, `YUKIOSHI_SERVER_PASSWORD` does not grant access to `POST /trigger`.
- **Constant-time comparison**: Token verification computes SHA-256 digests and compares them using `crypto.timingSafeEqual` to protect against timing attacks. Tokens must be at least 32 characters long.
- **Untrusted prompts & restricted modes**: Prompts sent to `POST /trigger` may come from external or untrusted sources. Therefore, triggers only support `"review"` (default, where a small model evaluates and approves/rejects non-low-risk actions) or `"plan"` (read-only exploration) modes. Unattended `"auto-all"` is prohibited and refused.
- **Directory boundary**: Triggers can only run in directories explicitly enumerated in `triggers.directories` within the user's global configuration (`~/.config/yukioshi/yukioshi.json` on Linux/macOS, `%APPDATA%\yukioshi\yukioshi.json` on Windows). Project configurations cannot enable triggers or expand the directory list.
- **Payload limits**: Request bodies are capped at 64 KB and strictly validated to reject unknown fields.
- **Concurrency locking**: Only one run per directory may execute at any given time. Concurrent attempts return HTTP 409 Conflict until the active run finishes.
- **Audit logging**: When audit logging is enabled (`audit.enabled`), every accepted trigger is logged to the local audit trail as a `trigger` event with session ID, directory, mode, the model if one was sent, and the masked prompt.

## Built-in operation timeouts

Operations that invoke external binaries or network requests enforce built-in timeout safeguards so a frozen process, lock contention, or network interruption cannot hang YukiOshi indefinitely:

| Operation | Default timeout | Override variable / setting | Details |
| --------- | --------------- | --------------------------- | ------- |
| **Git commands** | 120 seconds (`120000` ms) | `YUKIOSHI_GIT_TIMEOUT_MS` | Covers internal git status, diff, and revision checks |
| **Ripgrep searches** | 120 seconds (`120000` ms) | `YUKIOSHI_RIPGREP_TIMEOUT_MS` | Kills search processes that stop responding |
| **Code formatters** | 60 seconds | `YUKIOSHI_FORMATTER_TIMEOUT_SECONDS` | Limits formatter execution after file edits |
| **HTTP fetches** | 30 seconds (`30000` ms) | `YUKIOSHI_FETCH_TIMEOUT_MS` | Covers response headers and inter-chunk delays |
| **CLI upgrades** | 5 minutes (`300000` ms) | `YUKIOSHI_UPGRADE_TIMEOUT_MS` | Governs release downloads during `yukioshi upgrade` |
| **Scheduled jobs** | 2 hours (`7200` s) | `YUKIOSHI_SCHEDULE_MAX_RUN_SECONDS` | Stops unattended scheduled runs that exceed runtime |
| **ACP agent delegation** | 30 minutes (`1800000` ms) | `delegate.agents.<name>.timeout` | Session execution limit for delegated ACP agents |
| **ACP protocol handshake** | 60 seconds (`60000` ms) | `delegate.agents.<name>.handshakeTimeout` | Step limit for ACP `initialize` and session setup |
| **OAuth requests** | 30 seconds (`30000` ms) | — | Per-request timeout for auth endpoints |
| **Device-code sign-in** | 15 minutes (`900000` ms) | — | Total expiration window for device authorization |

## Process lifecycle and signals

Every child process and worker process that YukiOshi starts is tracked in an internal process registry (`ChildRegistry`). When YukiOshi terminates or receives an operating system signal:

- **Signal trapping**: YukiOshi catches `SIGINT` (Ctrl+C), `SIGTERM` (termination signal from process supervisors or containers), and `SIGHUP` (terminal closure or hangup).
- **Graceful shutdown**: Before exiting, YukiOshi runs registered shutdown hooks (giving running turns up to two seconds to abort cleanly) and then terminates all registered child processes. Children started in their own process groups are signalled as a group, ensuring grandchildren are terminated as well. Processes that do not exit after a two-second grace period receive `SIGKILL`.
- **Worker thread propagation**: Worker threads report child processes back to the main thread over a dedicated broadcast channel, ensuring signal handlers cleanly terminate worker-spawned processes too.
- **Exit codes**: YukiOshi exits with standard POSIX signal exit codes:
  - `130` for `SIGINT`
  - `143` for `SIGTERM`
  - `129` for `SIGHUP`

## Session recovery

If the YukiOshi process terminates abruptly (such as from `SIGKILL`, system reboot, or power loss), turns may have been left running on disk:

- **Running turn markers**: Active sessions maintain small running-turn marker files containing the session ID and owner process PID in `<state>/running-turns/`. When inspecting active sessions or loading a session, YukiOshi checks process liveness and removes stale markers left behind by dead processes.
- **Interrupted turn cleanup**: When a session with an orphaned running turn is loaded or a new prompt is sent, YukiOshi detects that the owning process is no longer alive. Incomplete assistant messages are closed and marked as aborted (`MessageAbortedError`), and any pending or in-progress tool executions are updated to status `error` with `interrupted: true` ("Tool execution was interrupted: the process running it ended unexpectedly").
- **Clean session state**: This recovery mechanism guarantees sessions never remain permanently locked in a "busy" state after unexpected crashes, allowing you to resume work, run new prompts, or safely export session history.

## Reporting a security problem

Please report vulnerabilities privately; see [SECURITY.md](../SECURITY.md).
