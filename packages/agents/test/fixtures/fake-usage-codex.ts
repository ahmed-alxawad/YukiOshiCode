// A stand-in for `codex app-server` for the usage tests, in the JSON-RPC format of the app-server (see the Rust
// fixtures in wt-agents/crates/codex/tests/fixtures). It answers `initialize`, `account/rateLimits/read` from a state
// file, `thread/start` and `turn/start`; a turn emits `account/rateLimits/updated` and `turn/completed`.
// Started as `bun fake-usage-codex.ts <state file> app-server --listen stdio://`; the state file is
// `{"five_hour": {"used": n, "resets": seconds}, "seven_day": ...}`.
import { readFileSync } from "node:fs"
import { createInterface } from "node:readline"

const statePath = process.argv[2]
if (process.argv.includes("--version")) {
  process.stdout.write("codex-cli 0.180.0\n")
  process.exit(0)
}
const THREAD = "00000000-0000-4000-8000-00000000c0de"
type Window = { used: number; resets: number }
type State = Partial<Record<"five_hour" | "seven_day", Window>>

function state(): State {
  return JSON.parse(readFileSync(statePath, "utf8")) as State
}

function write(message: unknown): void {
  process.stdout.write(`${JSON.stringify(message)}\n`)
}

/** The rateLimits object of the app-server: the used percent and the reset in seconds. */
function rateLimits(): Record<string, unknown> {
  const current = state()
  const window = (value: Window | undefined, minutes: number) =>
    value ? { usedPercent: value.used, windowDurationMins: minutes, resetsAt: value.resets } : null
  return {
    limitId: "codex",
    limitName: null,
    normalModelSlug: null,
    primary: window(current.five_hour, 300),
    secondary: window(current.seven_day, 10080),
    rateLimitReachedType: null,
  }
}

const SANDBOX: Record<string, string> = { "read-only": "readOnly", "workspace-write": "workspaceWrite", "danger-full-access": "dangerFullAccess" }

const lines = createInterface({ input: process.stdin })
lines.on("line", (line) => {
  if (line.trim() === "") return
  const message = JSON.parse(line) as { id?: number; method?: string; params?: Record<string, unknown> }
  if (message.method === undefined || message.id === undefined) return
  const params = message.params ?? {}
  switch (message.method) {
    case "initialize":
      write({ id: message.id, result: { platformFamily: "unix", platformOs: "linux" } })
      return
    case "account/rateLimits/read":
      write({ id: message.id, result: { ordinaryUsageAllowed: true, rateLimits: rateLimits(), rateLimitsByLimitId: { codex: rateLimits() } } })
      return
    case "thread/start": {
      // The app-server reports the approval policy and sandbox it runs with: the asked ones, as the Rust side checks them.
      const sandbox = String(params.sandbox ?? "read-only")
      write({
        id: message.id,
        result: {
          thread: { id: THREAD, sessionId: THREAD, preview: "", ephemeral: false, modelProvider: "openai", status: { type: "idle" } },
          approvalPolicy: params.approvalPolicy,
          sandbox: { type: SANDBOX[sandbox] ?? "readOnly", networkAccess: false, excludeSlashTmp: true, excludeTmpdirEnvVar: true },
        },
      })
      return
    }
    case "turn/start": {
      const turn = { id: "00000000-0000-4000-8000-00000000d00d", items: [], itemsView: "notLoaded", status: "inProgress", error: null }
      write({ id: message.id, result: { turn } })
      write({ method: "account/rateLimits/updated", params: { rateLimits: rateLimits(), emittedAtMs: Date.now() } })
      write({
        method: "turn/completed",
        params: { threadId: THREAD, turn: { ...turn, status: "completed", completedAt: Date.now(), durationMs: 1 } },
      })
      return
    }
    default:
      write({ id: message.id, error: { code: -32601, message: `unsupported in fake: ${message.method}` } })
  }
})
