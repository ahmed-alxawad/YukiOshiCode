// A stand-in for `claude` for the usage tests, in the stream-json format of Claude Code (see the Rust fixtures in
// wt-agents/crates/claude/tests/fixtures). It answers `initialize` and the official `get_usage` request from a state
// file, and a user message with a turn that reports the rate limits as a `rate_limit_event`. Started as
// `bun fake-usage-claude.ts <state file>`; the state file is `{"five_hour": {"used": n, "resets": seconds}, "seven_day": ...}`.
import { readFileSync } from "node:fs"
import { createInterface } from "node:readline"

const statePath = process.argv[2]
const SESSION = "00000000-0000-4000-8000-00000000e2e0"
type Window = { used: number; resets: number }
type State = Partial<Record<"five_hour" | "seven_day", Window>>

function state(): State {
  return JSON.parse(readFileSync(statePath, "utf8")) as State
}

function write(message: unknown): void {
  process.stdout.write(`${JSON.stringify(message)}\n`)
}

/** The windows as `get_usage` answers them: utilization in percent, the reset as an RFC 3339 time. */
function limits(): Record<string, unknown> {
  const current = state()
  const out: Record<string, unknown> = {}
  for (const key of ["five_hour", "seven_day"] as const) {
    const window = current[key]
    if (!window) continue
    out[key] = { utilization: window.used, utilization_precise: window.used, resets_at: new Date(window.resets * 1000).toISOString() }
  }
  return { rate_limits_available: true, rate_limits: out }
}

/** The windows as a `rate_limit_event` reports them: utilization as a fraction, the reset in seconds. */
function unified(): Record<string, unknown> {
  const current = state()
  const out: Record<string, unknown> = {}
  for (const key of ["five_hour", "seven_day"] as const) {
    const window = current[key]
    if (window) out[key] = { utilization: window.used / 100, resetsAt: window.resets, status: "allowed" }
  }
  return out
}

const lines = createInterface({ input: process.stdin })
lines.on("line", (line) => {
  if (line.trim() === "") return
  const message = JSON.parse(line) as { type: string; request_id?: string; request?: { subtype: string } }
  if (message.type === "control_request") {
    const subtype = message.request?.subtype
    const response = subtype === "get_usage" ? limits() : { commands: [], models: [] }
    write({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response } })
    return
  }
  if (message.type === "user") {
    const now = new Date().toISOString()
    write({ type: "system", subtype: "init", cwd: process.cwd(), session_id: SESSION, tools: [], model: "claude-haiku-5-5" })
    const windows = unified()
    const first = Object.values(windows)[0] as { resetsAt: number } | undefined
    write({
      type: "rate_limit_event",
      rate_limit_info: { status: "allowed", resetsAt: first?.resetsAt, rateLimitType: "five_hour", unifiedWindows: windows },
      uuid: crypto.randomUUID(),
      session_id: SESSION,
      written_at: now,
    })
    write({
      type: "result",
      subtype: "success",
      is_error: false,
      result: "done",
      session_id: SESSION,
      stop_reason: "end_turn",
      num_turns: 1,
      total_cost_usd: 0,
      duration_ms: 1,
      usage: { input_tokens: 2, output_tokens: 2, cache_read_input_tokens: 0, cache_creation_input_tokens: 0 },
      modelUsage: {},
      terminal_reason: "completed",
      written_at: now,
    })
  }
})
