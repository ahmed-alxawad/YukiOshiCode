import { expect, test } from "bun:test"
import { chmod, copyFile, mkdir, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { spawnSync } from "node:child_process"
import { connect, type AgentsClient } from "@yukioshi/agents"
import { ensureAgentsDir } from "@yukioshi/agents/socket"
import { policyOf } from "@yukioshi/core/background-agents/setup"
import type { Network } from "@yukioshi/agents/types"

// The three network levels against the real backend (yukioshi-agentd), with the crate's fake agent as `claude`. The
// backend gets the allowed hosts on connect (`--allow-host`), and each job gets its level in its policy: the names must
// match on both sides, so a level the backend does not know is refused. The fake agent talks to no network; nothing
// leaves the computer. Runs only when YUKIOSHI_AGENTD_TEST is set, with YUKIOSHI_AGENTD and YUKIOSHI_AGENTD_FAKE_CLAUDE.

const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

test.skipIf(!enabled)("the real backend takes the allowed hosts and each network level of a job", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "yukioshi-network-"))
  const dataDir = path.join(root, "agents-data")
  const claude = path.join(root, "bin", "claude")
  let client: AgentsClient | undefined
  // The jobs are stopped at the end: an idle agent would otherwise keep the backend running.
  const started: string[] = []
  try {
    await mkdir(path.dirname(claude), { recursive: true })
    await ensureAgentsDir(dataDir)
    await copyFile(FAKE!, claude)
    await chmod(claude, 0o755)

    client = await connect({
      dataDir,
      program: BACKEND,
      startIfMissing: true,
      programs: { claude },
      allowHosts: ["api.example.com", ".example.org"],
    })

    const run = async (network: Network) => {
      const spec = {
        client_id: crypto.randomUUID(),
        agent: "claude" as const,
        prompt: `network ${network}`,
        cwd: root,
        policy: policyOf([], "manual", network),
        limits: { minutes: 5, turns: 2, cost_usd: null },
        session: "fresh" as const,
      }
      const job = await client!.call("job.start", spec)
      started.push(job.id)
      const [done] = await client!.call("job.wait", { jobs: [job.id], seconds: 60 })
      return done!
    }

    for (const network of ["off", "service", "full"] as const) {
      const job = await run(network)
      // The job ends its turn (idle) or is waiting; it must not have failed on its level.
      expect(["idle", "done", "waiting"]).toContain(job.state)
    }

    // A level the backend does not know is refused, so the names are checked on both sides.
    const unknown = { ...policyOf([], "manual", "service"), network: "everything" as unknown as Network }
    await expect(
      client.call("job.start", {
        client_id: crypto.randomUUID(),
        agent: "claude",
        prompt: "unknown",
        cwd: root,
        policy: unknown,
        limits: { minutes: 5, turns: 2, cost_usd: null },
        session: "fresh",
      } as never),
    ).rejects.toThrow()
  } finally {
    for (const job of started) await client?.call("job.stop", { job }).catch(() => undefined)
    await client?.close()
    // The backend and its job sandboxes are stopped by their paths, which only this run has.
    spawnSync("pkill", ["-f", root])
    await rm(root, { recursive: true, force: true })
  }
}, 180_000)
