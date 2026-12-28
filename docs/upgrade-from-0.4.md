# Upgrading from 0.4.2

Version 0.5.0 runs on OpenCode 2.6.7. Your sessions, settings and sign-ins
carry over. Most people need only the steps below.

## What happens on the first start

- **Sessions and database.** `yukioshi.db` is upgraded in place. Sessions still
  list and continue.
- **A 0.4.2 window that is still open** can be used to the end. What you do there is
  brought over the next time 0.5.0 starts its background service. Do not continue the same session
  in both versions: 0.5.0 then keeps its own copy, and the later replies stay in 0.4.2 only.
- **Sign-ins.** Credentials in the old `auth.json` are imported.
- **Settings.** `yukioshi.json` and `opencode.json` are read as before. 0.4.2
  names still work: `web_search`, `lsp_tool`, `subagent_depth`, the `shell`
  object (now `shell_options`), and camelCase MCP names. A setting in its new
  place wins over the old name, and a conflict is reported.
- **Terminal settings.** The first time you open the terminal interface, theme,
  keybindings and scroll settings in `tui.json` are copied into `cli.json`.
  `tui.json` is left in place.
- **Code search.** If you use `code_search`, its index is built again on the first
  search. This sends your code to the embedding service you configured, which can cost
  money if it is a paid one (see [Features](features.md#semantic-code-search)).
- **Update check.** A daily check runs as before, and the update notice is shown once.

## Steps

1. Run `yukioshi doctor` and read anything it reports. It is also where the settings
   that "a message says so" about below are named, on a `hint` line for each.
2. Run `yukioshi trust .` in each project you use, after you have looked at its
   `yukioshi.json`, hooks, MCP servers, formatters and language servers. Until
   then those do not run. Projects with their own local model provider (Ollama,
   vLLM, LM Studio) need this too.
3. Check the shell sandbox with `yukioshi debug sandbox`. On Linux install the
   `bubblewrap` package if it is missing. On Windows it is off until you set
   `"sandbox": { "enabled": true }`.
4. If you run `yukioshi serve`, set `YUKIOSHI_SERVER_PASSWORD` (or use the
   password it prints) and send the username `yukioshi`, or the one in
   `YUKIOSHI_SERVER_USERNAME`.
5. Replace `yukioshi serve` options that you gave at the top level with
   `yukioshi serve --port`, `--hostname`, `--mdns` and `--cors`.
6. Replace `yukioshi plug` with `yukioshi plugin`.
7. Check your agent files with `yukioshi agent validate`. Tool lists, permission
   modes, `maxTurns` and hooks in them now take effect; `effort` does only for agents
   defined in the settings file, and `validate` names what is ignored.

## New and on by default

- **Background agents.** `yukioshi jobs` runs other agent programs in the
  background, inside a sandbox. `background_agents` in your own config turns it
  off or limits it (see [Agents](agents.md)).

## Settings that changed meaning or stopped working

| 0.4.2 setting | 0.5.0 |
| --- | --- |
| `mcp.<name>.allowPrivateAddress` | kept as `allow_private_address` on the server entry |
| remote MCP server at a private address | refused unless `allow_private_address` is `true` |
| `mcp.<name>.inherit_env` | kept; local servers otherwise get only system variables |
| agent `initialPrompt`, `background`, `fork`, `isolation`, `mcpServers` | not carried over; a message says so |
| agent `color` as a theme name | kept as written; may not show |
| `background_shell.buffer_kb` | no effect; a message says so |
| `logLevel`, `layout`, `server.*`, `compaction.prune`, `compaction.tail_turns`, most `experimental.*` | removed; a message says so |
| `browser.engine` `firefox` or `webkit` | use `brave`, `chrome`, `chromium` or `msedge` |
| `--share` on `run` | not available in this build |

A server entry that only sets `enabled: false` switches off a server of the
same name defined in another file.

## Command changes

- `yukioshi plug` is gone: use `yukioshi plugin`.
- `--port`, `--hostname`, `--mdns`, `--mdns-domain` and `--cors` are options of
  `yukioshi serve`, not of the top-level command.
- `yukioshi debug lsp` and `yukioshi debug snapshot` are gone.
- `--log-level` takes lowercase values, for example `debug`.
- The server username is `yukioshi`. The name `opencode` is not accepted.

## Going back to 0.4.2

Follow [Rolling back](installation.md#rolling-back) and switch automatic updates off
first. 0.4.2 still opens your data after 0.5.0 has upgraded it, but it does not show
sessions or replies you made with 0.5.0. They come back when you upgrade again, together
with what you did in 0.4.2 meanwhile.

## If something does not work

- `yukioshi debug config` shows which files are read and which entries were skipped.
- `yukioshi doctor --network` checks the provider hosts.
- Report anything that is missing from this page or that behaves differently
  from 0.4.2 with the output of `yukioshi debug info`.
