// A fake ACP agent for the job tests: it speaks the protocol that the backend's Antigravity and
// OpenCode adapters use (JSON-RPC lines on stdio). A prompt with "ask before echo" raises a permission
// request and waits for the answer; "slow turn" streams a little and waits until it is cancelled; any
// other prompt ends its turn at once. Started through a wrapper named after the program it stands for.
import { createInterface } from "node:readline"

const send = (msg) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...msg })}\n`)
const update = (session, body) => send({ method: "session/update", params: { sessionId: session, update: body } })
const text = (prompt) => (prompt ?? []).map((part) => part.text ?? "").join(" ")
const configOptions = (model) => [
  { id: "model", name: "Model", category: "model", type: "select", currentValue: model, options: [{ value: model, name: "Fake model" }] },
  { id: "mode", name: "Session Mode", category: "mode", type: "select", currentValue: "build", options: [{ value: "build", name: "build" }] },
]

if (process.argv.includes("--version")) {
  console.log("fake-acp 0.0.1")
  process.exit(0)
}

let sessions = 0
let waiting = null // { id, session, prompt, slow, toolCall } of the turn that waits for an answer
const pendingPrompts = new Map()

function finish(id, stopReason) {
  send({ id, result: { stopReason, usage: { inputTokens: 0, outputTokens: 0, totalTokens: 0 }, _meta: {} } })
}

const rl = createInterface({ input: process.stdin })
rl.on("line", (line) => {
  let msg
  try {
    msg = JSON.parse(line)
  } catch {
    return
  }
  // An answer to our permission request.
  if (msg.id !== undefined && !msg.method && waiting && msg.id === waiting.requestId) {
    const outcome = msg.result?.outcome
    const allowed = outcome?.outcome === "selected" && outcome.optionId === "allow"
    const turn = waiting
    waiting = null
    update(turn.session, { sessionUpdate: "agent_message_chunk", messageId: "m-after", content: { type: "text", text: allowed ? "allowed" : "refused" } })
    finish(turn.id, "end_turn")
    return
  }
  switch (msg.method) {
    case "initialize":
      send({ id: msg.id, result: { protocolVersion: 1, agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {} } }, authMethods: [], agentInfo: { name: "fake-acp", version: "0.0.1" } } })
      return
    case "session/new": {
      sessions += 1
      send({ id: msg.id, result: { sessionId: `fake-session-${sessions}`, configOptions: configOptions("fake/fake-model") } })
      return
    }
    case "session/set_config_option":
    case "session/set_mode":
    case "session/load":
    case "session/resume":
      send({ id: msg.id, result: { configOptions: configOptions("fake/fake-model") } })
      return
    case "session/cancel": {
      const turn = pendingPrompts.get(msg.params?.sessionId)
      if (turn) {
        pendingPrompts.delete(msg.params.sessionId)
        finish(turn.id, "cancelled")
      }
      if (waiting && waiting.session === msg.params?.sessionId) waiting = null
      return
    }
    case "session/prompt": {
      const session = msg.params.sessionId
      const prompt = text(msg.params.prompt)
      if (prompt.includes("ask before echo")) {
        const requestId = `perm-${msg.id}`
        waiting = { id: msg.id, session, requestId }
        send({
          id: requestId,
          method: "session/request_permission",
          params: {
            sessionId: session,
            toolCall: { toolCallId: `call-${msg.id}`, title: "echo hi", kind: "execute", status: "pending", rawInput: { CommandLine: "echo hi" } },
            options: [
              { optionId: "allow", name: "Allow", kind: "allow_once" },
              { optionId: "deny", name: "Deny", kind: "reject_once" },
            ],
          },
        })
        return
      }
      if (prompt.includes("slow turn")) {
        pendingPrompts.set(session, { id: msg.id })
        update(session, { sessionUpdate: "agent_message_chunk", messageId: "m-slow", content: { type: "text", text: "part 0 " } })
        return
      }
      update(session, { sessionUpdate: "agent_message_chunk", messageId: "m-hello", content: { type: "text", text: `Hello from the fake model (${prompt.trim()}).` } })
      finish(msg.id, "end_turn")
      return
    }
    default:
      if (msg.id !== undefined) send({ id: msg.id, error: { code: -32601, message: `unsupported ${msg.method}` } })
  }
})
rl.on("close", () => process.exit(0))
