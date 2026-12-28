import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { chmod, copyFile, mkdir, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { connect } from "@yukioshi/agents"

// The real backend with the fake agent. Runs only when the variables of the other real tests are set.
const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

test.skipIf(!enabled)(
  "a paused queue holds a new job across a new connect, and runs it after the release",
  async () => {
    const root = await mkdtemp(path.join(tmpdir(), "yukioshi-real-"))
    const claude = path.join(root, "claude")
    const options = { dataDir: path.join(root, "data"), program: BACKEND!, programs: { claude }, keepRunning: false }
    await mkdir(options.dataDir, { recursive: true })
    await copyFile(FAKE!, claude)
    await chmod(claude, 0o755)
    const first = await connect(options)
    let second: Awaited<ReturnType<typeof connect>> | undefined
    try {
      await first.call("jobs.pause", {})
      const job = await first.call("job.start", { agent: "claude", prompt: "hello", cwd: root })
      await new Promise((resolve) => setTimeout(resolve, 3000))
      second = await connect(options)
      expect((await second.call("job.get", { job: job.id })).state).toBe("queued")
      await second.call("jobs.resume_queue", {})
      let state = "queued"
      for (let i = 0; i < 200 && (state === "queued" || state === "starting" || state === "working"); i++) {
        await new Promise((resolve) => setTimeout(resolve, 100))
        state = (await second.call("job.get", { job: job.id })).state
      }
      expect(["idle", "done"]).toContain(state)
    } finally {
      await first.close()
      await second?.close()
      // The backend outlives its clients: stop what was started with this folder, and nothing else.
      spawnSync("pkill", ["-f", root])
      await rm(root, { recursive: true, force: true })
    }
  },
  60_000,
)
