# yukioshi-agent-acp

Adapter for agents that speak the Agent Client Protocol (ACP) over stdin and stdout (JSON-RPC 2.0):
Antigravity (`agy acp --sandbox`) and OpenCode (`opencode acp`). One process per program serves all
sessions of that adapter (`src/host.rs`) and restarts on the next turn if it exits, restoring the
session via `session/load` or `session/resume` when supported.

## Supported programs

Defined in `src/launch.rs`:

| Program | Launch | Quota command | Asks before actions |
|---|---|---|---|
| Antigravity (`AgentKind::Antigravity`) | `agy acp --sandbox` | `agy usage` (`30s` timeout, `USAGE_LIMIT` in `src/adapter.rs`) | Guarded by `ANTIGRAVITY_ASKS` (`false` by default) |
| OpenCode (`AgentKind::Opencode`) | `opencode acp` | None (`unknown` note) | `true` (`ask_mode: None`) |

## Turn text

- `agent_message_chunk` updates emit `EventBody::Text` deltas and are buffered in `Reply` (`src/map.rs`),
  capped at 1 MiB (`REPLY_LIMIT`). If cut, a warning notice is emitted at turn end.
- Buffered text is emitted as `EventBody::Message` before each `Tool` or `FileChange` event and at the
  end of the turn (`send_reply` in `src/session.rs`), so `job.result` receives the complete reply.
- Replayed history emitted before a turn starts (such as during `session/load`) is cleared at the start
  of `run_turn` via `finish_turn`.

## Token reporting

- Per-turn token counts (`src/map.rs`, `src/session.rs`) are read from the `session/prompt` response
  (`result.usage`) when present, and otherwise fall back to the latest `usage_update` notification's
  `_meta.antigravity.turnUsage` (for example on cancelled or failed turns).
- `tokens_from_usage` maps `inputTokens` to `input` (uncached), `outputTokens` to `output` (which
  includes `thoughtTokens`), `cachedReadTokens` to `cache_read` (default `0`), and `cachedWriteTokens`
  to `cache_write` (default `0`), with `cost_usd: None`. Turn counts are added to the session total and
  emitted as `EventBody::Tokens`.
- `usage_update` notices report `"context: {used} of {size} tokens in use"` when `used` and `size` are
  present, or `"context: {total} tokens used in this turn"` when `_meta.antigravity.turnUsage.totalTokens`
  is present.

## Quota (`agy usage`)

`AcpAdapter::usage` runs `agy usage` with `USAGE_LIMIT` (30 seconds) and parses tab-separated quota
rows in `src/usage.rs` (`windows_from_agy`), expanding `Gemini`, `Claude`, and `GPT` group rows across
known models from the running process.

## Permission policy guard

`ANTIGRAVITY_ASKS` (`src/launch.rs`) is `false` while `agy acp` is not verified to send permission
requests for commands, file edits, and network access:

- While `asks_before_actions` is `false`, `AgentInfo::abilities.permission_requests` is `false`, and
  `AcpAdapter::open` refuses any session whose policy does not allow everything (`Access::Full`,
  `network: true`, and allow-all `*` rules with no denies for `Command`, `Edit`, `Network`, `Read`,
  and `Tool`).
- When `asks_before_actions` is `true` and `ask_mode` is set (`ANTIGRAVITY_ASK_MODE = "default"`),
  `Core::ask_before_acting` requires `mode` to offer that value and confirms it via
  `session/set_config_option` before starting turns.
- `session/request_permission`, `elicitation/create`, and `fs/read_text_file` are handled against the
  session `Policy` (`src/permission.rs`, `src/files.rs`); `fs/write_text_file` and `terminal/*` are
  refused.
