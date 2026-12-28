// End to end through the real built backend and this package's client: a fake Antigravity job and
// a fake OpenCode job each go through start, a permission request, the answer, stop and resume.
// The agents are fake ACP programs (fixtures/fake-acp-agent.mjs) that the backend starts in place of
// the real ones. Set YUKIOSHI_AGENTD to the built backend (cargo build -p yukioshi-agentd).
// Questions (input requests) are not part of these programs' protocol: only permissions are checked.
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { describe, expect, test } from "bun:test"
import { connect } from "../src/connect"
import type { AgentsClient } from "../src/api"
import type { AgentKind, JobInfo, JobState } from "../src/types"
import { finishStartedBackend, makeDataDir, removeDataDir } from "./helpers"

const program = process.env.YUKIOSHI_AGENTD
const fixture = join(import.meta.dir, "fixtures", "fake-acp-agent.mjs")
// The fake is plain JavaScript; node is the runtime the sandbox shows (see fakeAgent).
const NODE = "/usr/bin/node"
const realTest = program && existsSync(NODE) ? test : test.skip

/**
 * Writes a program named `kind` that is the fake ACP agent itself, run by node: the sandbox of the
 * backend shows a job only the system's programs and its own folder, so a wrapper that calls bun
 * from elsewhere would end during the handshake.
 */
function fakeAgent(dir: string, kind: AgentKind): string {
  const script = join(dir, kind)
  writeFileSync(script, `#!${NODE}\n${readFileSync(fixture, "utf8")}`)
  chmodSync(script, 0o755)
  return script
}

/** Waits until the job is in one of `states`, or fails after the time given. */
async function until(client: AgentsClient, job: string, states: JobState[], seconds = 60): Promise<JobInfo> {
  const deadline = Date.now() + seconds * 1000
  for (;;) {
    const [info] = await client.call("job.wait", { jobs: [job], seconds: 5 })
    if (process.env.JOBS_DEBUG) console.log("state", info?.state, JSON.stringify(info?.requests))
    if (info && states.includes(info.state)) return info
    if (info && ["done", "failed", "stopped"].includes(info.state) && !states.includes(info.state)) {
      const r = await client.call("job.result", { job })
      throw new Error(`job ${job} ended as ${info.state} while waiting for ${states.join(",")}: ${JSON.stringify(r.error)} ${r.text}`)
    }
    if (Date.now() > deadline) throw new Error(`job ${job} did not reach ${states.join(",")}: ${JSON.stringify(info)}`)
  }
}

describe("agent jobs through the real backend", () => {
  for (const kind of ["antigravity", "opencode"] as const) {
    realTest(`${kind}: start, permission request, answer, stop, resume`, async () => {
      const dataDir = await makeDataDir()
      const cwd = join(dataDir, "work")
      mkdirSync(cwd)
      const programs = { [kind]: fakeAgent(dataDir, kind) }
      const client = await connect({ dataDir, program, startIfMissing: true, programs })
      try {
        // start: a turn that asks for a permission, then gets an answer and ends.
        const first = await client.call("job.start", { prompt: "ask before echo", cwd, agent: kind, policy: { network: "off" } })
        const waiting = await until(client, first.id, ["waiting"])
        const request = waiting.requests[0]
        expect(request?.kind).toBe("permission")
        // answer: allow once, the turn ends with the agent's answer and the job waits for the next message.
        await client.call("job.answer", { job: first.id, request: request!.id, answer: { decision: "allow", scope: "once" } })
        const answered = await until(client, first.id, ["idle"])
        expect(answered.requests).toHaveLength(0)
        const result = await client.call("job.result", { job: first.id })
        expect(result.text).toContain("allowed")

        // stop: a job that streams and waits until stopped, and the finished one stopped as well.
        const slow = await client.call("job.start", { prompt: "slow turn", cwd, agent: kind, policy: { network: "off" } })
        await until(client, slow.id, ["working"])
        await client.call("job.stop", { job: slow.id })
        await until(client, slow.id, ["stopped"])
        await client.call("job.stop", { job: first.id })
        await until(client, first.id, ["stopped"])

        // resume: the stopped job goes on in its own session and answers again.
        // The settings of the caller may allow more by now: the job keeps the level it was started with.
        const again = await client.call("job.resume", { job: first.id, policy: { network: "service" } })
        expect(again.network).toBe("off")
        const sent = await client.call("job.send", { job: first.id, text: "after resume", policy: { network: "full" } })
        expect(sent.network).toBe("off")
        await until(client, first.id, ["idle"])
        const resumed = await client.call("job.result", { job: first.id })
        expect(resumed.text).toContain("after resume")
      } finally {
        await finishStartedBackend(dataDir).catch(() => undefined)
        await client.close()
        await removeDataDir(dataDir)
      }
    }, 120_000)
  }
})
