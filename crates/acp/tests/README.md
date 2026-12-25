# Test fixtures of the ACP adapter

## What is here

- `fixtures/opencode/session.jsonl`: one recorded session of `opencode acp`, one JSON object per
  line, with `dir` (`in` = backend to agent, `out` = agent to backend) and `msg`. Lines with
  `mark` divide it into parts: `start`, `normal`, `permission`, `cancel`, `load`, `after_load`.
- `fixtures/agy/usage.tsv`: the four lines of `agy usage` as written in
  `reports/backend-2026-12/analysis/prefix-and-usage.md`. It was not captured from a run of this
  adapter, and the tests that use it check the parser only.
- `fake_agent/mod.rs`: a fake agent that plays a script (a recording, or steps built in a test). It
  fails the test when the backend sends a message the script did not expect.
- `replay.rs`: the scenarios.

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
- Antigravity: no answer was recorded, so it is not known whether `agy acp` sends `usage`. If it
  does not, its jobs show zero tokens. Not verified.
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

## Still to record with the real Antigravity (`agy acp`)

Nothing below was recorded, because Antigravity has no quota right now and must not be started.
Each item needs a short real session in an empty folder, with personal data removed.

1. `initialize`: the real `agentCapabilities` (`loadSession`, `sessionCapabilities`) and whether
   `authMethods` appear. Abilities are read from this answer, so it must be checked.
2. `session/new`: the `configOptions` for the `model` option (ids and value format) and the
   `mode` option, and whether `session/set_config_option` for the model is accepted.
3. A normal turn: the `session/update` kinds that really appear (text, thought, tool kinds `read`,
   `execute`, `edit`, `search`, `fetch`), and the `stopReason` values.
4. A permission request: the `toolCall` shape, the option ids and kinds (`allow_once`,
   `allow_always`, `reject_once`, `reject_always`), and the `autoReview` metadata of auto mode.
5. File access: whether agy sends `fs/read_text_file` when `readTextFile` is offered, and
   whether it sends `fs/write_text_file` or `terminal/*` at all. The backend offers no terminal
   and no write, so the replies must be checked.
6. Cancel: the `stopReason` after `session/cancel`, the answer to a permission request that was
   open at cancel time, and whether a second `session/prompt` steers the running turn or waits. The
   backend currently queues every message, so this is open.
7. `session/load` and `session/resume`: the replay of history, and the error for sessions saved by
   the desktop or IDE app (`-32002`).
8. Sign-in: the error code and text when the session needs a login (expected `-32000`). Do this
   without signing in and without reading any sign-in file.
9. `elicitation/create`: whether `elicitation/create` is sent when the client does not offer it.
10. Exit: the exit code of `agy acp` when its input closes, and on a crash.
11. `agy usage`: the live output (tabs or spaces, group names, the reset format, whether the
    output says when it was measured). Its percentages are "remaining", and the group names decide
    which models a window counts for. Check the group names against the real model ids.
12. `--sandbox`: that the flag is accepted by `agy acp` and what it blocks.
13. Failure text of a quota stop: the backend marks a turn as a limit when the message contains
    "limit" or "quota". Check the real text.
14. Windows: whether `agy` there is an `.exe` or a `.cmd` shim. A `.cmd` cannot be started
    directly without `cmd /c`, which the spawner does not do yet.

## Not verified by these tests

- Windows and macOS run only the type check (`cargo check --target`), not the tests.
- Symlink checks ran on Linux only.
- A hard link to a file outside the folder is not detected.
