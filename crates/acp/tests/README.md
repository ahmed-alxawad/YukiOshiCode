# Test fixtures of the ACP adapter

## What is here

- `fixtures/opencode/session.jsonl`: one recorded session of `opencode acp`, one JSON object per
  line, with `dir` (`in` = backend to agent, `out` = agent to backend) and `msg`. Lines with
  `mark` divide it into parts: `start`, `normal`, `permission`, `cancel`, `load`, `after_load`.
- `fixtures/agy/usage.tsv`: the four lines of `agy usage` as written in
  `reports/backend-2026-12/analysis/prefix-and-usage.md`. It was not captured from a run of this
  adapter, and the tests that use it check the parser only.
- `fixtures/agy/live-usage.tsv`: sanitized live output of `agy usage` (piped TSV).
- `fixtures/agy/session.jsonl`: sanitized recorded sessions of `agy acp --sandbox` (1.6.4),
  divided by `mark` into: `start`, `normal`, `tools`, `cancel`, `permission`,
  `permission_cancel`, `load_unknown`, `load`, `resume`.
- `fake_agent/mod.rs`: a fake agent that plays a script (a recording, or steps built in a test). It
  fails the test when the backend sends a message the script did not expect.
- `replay.rs`: the OpenCode scenarios.
- `agy.rs`: the Antigravity (`agy acp` and `agy usage`) scenarios.

## How the OpenCode recording was made

- Source: the fork in the `feat/agent-backend` worktree, `packages/opencode`, started as
  `bun run src/index.ts acp` inside `R/verify/test-jail.sh`. The fork's own ACP server was used.
- Model: a local OpenAI-compatible endpoint on 127.0.0.1 with scripted replies (no network cost),
  set with `YUKIOSHI_CONFIG_CONTENT` for the process. Edits and bash ask for permission in that
  config.
- Script: initialize, `session/new`, a normal turn ("hello"), a turn that edits a file and gets an
  allow-once answer, a turn cancelled with `session/cancel`, then `session/load` of the same
  session in the same process and one more turn.
- Sanitising: the working folder path is written as `/work` (the replay puts its own folder
  there); the `available_commands_update` lines were removed because they list the user's local
  skills. No account data, tokens or environment values were in the output.
- Two things differ from a plain client: the fork sends `fs/write_text_file` after each approved
  edit, which the recorder answered with `null`. The backend refuses it with an error, so the
  replay checks only that an answer exists for that request. A new process cannot load a session
  of another one, because the fork keeps sessions in its data folder, which the jail deletes at the
  end of each run. So `session/load` was recorded in the same process.

## What the replay does not check

- Results of answers that the backend cannot give the same way (the `fs/write_text_file` answer).
- Timing. Each wait has a 5-second limit. One test waits 300 ms to show that an open request does
  not end by itself.

## What the backend reads from the answers

- Job text: the text of a turn is sent once, as one complete message, when the turn ends. It is
  the `agent_message_chunk` text since the turn began, cut at 1 MiB with a notice. Thoughts are not
  part of it.
- Tokens: a prompt answer may carry `usage` with `inputTokens` and `outputTokens` (the OpenCode
  recording has it, with zeros). Those are added to a running total for the session, which the
  engine expects. Cost and cache counts are not read and stay at zero.
- Antigravity: `agy acp` DOES send `usage` (`inputTokens`, `outputTokens`, `cachedReadTokens`,
  `cachedWriteTokens`, `thoughtTokens`, `totalTokens`) both in `PromptResponse` and in
  `usage_update._meta.antigravity.turnUsage`. Cost is not sent and stays `None`.
- Quota of Antigravity: `agy usage` is read with a 30-second limit in the adapter. The engine gives
  up after 10 seconds and lists the agent with `not read: ...` when it has no earlier number.

## Antigravity needs full access until a real run proves that it asks

- `Launch::asks_before_actions` is false for Antigravity, through `ANTIGRAVITY_ASKS` in `launch.rs`.
  While it is false, a job is refused unless its policy has full access, network on, and an
  allow-everything rule (`*`) for commands, edits, network, file reads and tool calls. A denied read
  or tool refuses the job too, because agy would still do it without asking.
- While it is false, the program is reported with `permission_requests: false`.
- When `ANTIGRAVITY_ASKS` is true, the session's `mode` option is set to `ANTIGRAVITY_ASK_MODE`
  (`default`) with `session/set_config_option`, the way the model is set. The session answer must
  list that value, and the answer must show it as the current value. Otherwise the job fails.
  `agy acp` documents the option id `mode` and the values `default`, `accept-edits`, `auto` and
  `plan` (packages/web/agy-acp.md, section "Models, thinking level, and modes"); the answers
  themselves were not recorded, so they are not verified.
- Setting `ANTIGRAVITY_ASKS` to true is the switch once the real run has shown that `agy acp` sends
  `session/request_permission` before each command, file change and network access.
- Not used: `--mode`, `--settings` and `--dangerously-skip-permissions` are not flags of `agy acp`
  (`agy acp --help`), and the settings file of the user is never changed.

## A line from the agent that is too long

A line of more than 16 MiB cannot be read, and it may have been a permission request or the end of
a turn. The reader then ends the process, which fails the open turn with the error and reports a
notice. Test: `a_line_too_long_to_read_ends_the_turn_with_an_error` in `replay.rs`.

## Recorded from real Antigravity 1.6.4 (`agy acp --sandbox` and `agy usage`)

Recorded against `agy` 1.6.4 with model `gemini-helium` in empty folders, with working folder
paths replaced by `/work`, session UUIDs replaced by `agy-session-1`, `available_commands_update`
lines removed, and all personal data scrubbed:

1. `initialize`: advertises `protocolVersion: 1`, `agentInfo` (`Antigravity ACP Server`, `1.6.4`),
   `agentCapabilities.loadSession: true`, `sessionCapabilities` (`resume`, `close`, `load`, `list`,
   `additionalDirectories`, `fork`), `promptCapabilities` (`image`, `audio`, `embeddedContext`),
   `mcpCapabilities` (`http`), `auth.logout`, `_meta.antigravity` (`tier`, `systemPrompt.append`,
   `autoReview`, `turnUsage`), and `authMethods` (`oauth-personal`, `gemini-api-key`,
   `agent-platform`).
2. `session/new`: returns `sessionId`, `models.availableModels`, `modes` (`default`, `accept-edits`,
   `auto`, `plan`; current `default`), and `configOptions`: `model` (`gemini-4-neon`,
   `gemini-4-carbon`, `gemini-helium`, `gemini-4-hydrogen`, `gemini-pro-orchestrator-neon`,
   `gemini-pro-orchestrator`, `claude-opus-5-5`, `claude-sonnet-5-5`), `thought_level` (`low`,
   `medium`, `high`, `xhigh`), and `mode`. `session/set_config_option` accepts `model` and `mode`
   and echoes the updated `currentValue`.
3. Normal & tool turns: `session/update` emits `config_option_update`, `usage_update` (initial
   `used: 0, size: 1048576`, then with `_meta.antigravity.turnUsage`), `session_info_update`,
   `agent_thought_chunk`, `agent_message_chunk`, and `tool_call` / `tool_call_update` (`kind`:
   `edit` for `write_file`, `read` for `read_file`, `execute` for `run_command`, `other` for
   `ask_question`). `PromptResponse` carries `stopReason` (`end_turn`, `cancelled`) and `usage`.
4. Permission request: in plain `mode: "default"`, `agy acp --sandbox` ran `write_file`,
   `read_file`, and `run_command` without sending `session/request_permission`. When a workspace
   `.agents/hooks.json` `PreToolUse` hook returned `{"decision":"force_ask"}`, `agy acp` sent
   `session/request_permission` with string `id`, `toolCall` (`sessionUpdate: "tool_call"`,
   `toolCallId`, `name`, `args`, `status: "pending"`, `kind`, `title`, `rawInput`), and `options`
   `[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]` (no
   `allow_always`, `reject_always`, or `autoReview` metadata appeared on that prompt). Replying
   `{"outcome":{"outcome":"selected","optionId":"allow"}}` executed the command and finished with
   `end_turn`.
5. File access & terminal: with `clientCapabilities` `fs: {readTextFile: true, writeTextFile: false}`
   and `terminal: false`, `agy acp` never sent `fs/read_text_file`, `fs/write_text_file`, or
   `terminal/*`; it ran its own internal `read_file`, `write_file`, and `run_command` tools.
6. Cancel & concurrent prompt: `session/cancel` ends a running turn with `stopReason: "cancelled"`.
   Sending `session/cancel` while `session/request_permission` is open marks the pending tool call
   `status: "failed"` and finishes the turn with `stopReason: "cancelled"` without requiring a
   permission reply (though the adapter also sends `outcome: "cancelled"`). Sending a second
   `session/prompt` while a turn is active supersedes/finishes the first turn (`stopReason:
   "end_turn"`) and runs the second prompt (the adapter still sets `steer: false` and queues
   turns sequentially).
7. `session/load` and `session/resume`: `session/load` on `"nonexistent-session-id"` returns
   JSON-RPC error `-32002` (`"Session not found: nonexistent-session-id"`). `session/load` on a
   valid id replays `user_message_chunk`, `agent_thought_chunk`, `agent_message_chunk`, and
   completed `tool_call` updates; `session/resume` restores without history replay.
8. Sign-in (`-32000`): running `agy acp --sandbox --gemini-dir <empty>` still attached to the
   authenticated app-data-dir and succeeded on `session/new`, while `--app-data-dir` rejected
   absolute paths with `-32603`. Live `-32000` when signed out was not triggered (no sign-out or
   sign-in file access was performed); `agy.rs` verifies `-32000` maps to `AgentError::SignedOut`.
9. `elicitation/create`: when `clientCapabilities` does not advertise `elicitation`, `agy acp` does
   not send `elicitation/create` (asking for a choice A/B used an internal `ask_question` tool call
   `kind: "other"` instead).
10. Exit: closing stdin causes `agy acp --sandbox` to exit cleanly with code `0`.
11. `agy usage`: when piped, prints 4 tab-separated lines (`Gemini Models` and `Claude and GPT
    models`, `Weekly Limit Remaining` and `Five Hour Limit Remaining`, percentage remaining, and
    ISO-8601 UTC reset time or empty trailing field; no "measured at" line). All 8 model ids from
    `session/new` `configOptions` match those two groups.
12. `--sandbox`: accepted by `agy acp --sandbox`; `touch ../outside.txt` inside `run_command`
    failed with `Read-only file system`, while writing `note.txt` inside `cwd` succeeded.

## Not verified by these tests

- Item 13 (live quota-exhaustion wire text): not triggered live because account quota > 0% and
  quota must not be exhausted; `agy.rs` tests that `"limit"` / `"quota"` errors map to `Outcome::Limit`.
- Item 14 (Windows `.exe`/`.cmd` shim runtime): Windows and macOS run only the type check
  (`cargo check --target`), not the tests.
- Item 8 live unauthenticated `-32000` wire error (not signed out during recording; verified via
  replay test in `agy.rs`).
- Symlink checks ran on Linux only.
- A hard link to a file outside the folder is not detected.
