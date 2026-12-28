import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { chmod, copyFile, mkdir, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { connect, type JobState } from "@yukioshi/agents"

// The real backend with the fake agent, as queue-pause-real.test.ts. Runs only when the variables of the other real
// tests are set. Stops only the jobs it started, and stops the backend of its own folder.
const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))
const FINISHED: JobState[] = ["done", "failed", "stopped"]

test.skipIf(!enabled)(
  "a job is renamed through the backend, and the newest finished jobs come first",
  async () => {
    const root = await mkdtemp(path.join(tmpdir(), "yukioshi-real-"))
    const claude = path.join(root, "claude")
    const options = { dataDir: path.join(root, "data"), program: BACKEND!, programs: { claude }, keepRunning: false }
    await mkdir(options.dataDir, { recursive: true })
    await copyFile(FAKE!, claude)
    await chmod(claude, 0o755)
    const client = await connect(options)
    try {
      const ids: string[] = []
      for (const prompt of ["first", "second", "third"]) {
        ids.push((await client.call("job.start", { agent: "claude", prompt, cwd: root })).id)
      }
      for (const id of ids) {
        let state = "queued"
        for (let i = 0; i < 200 && (state === "queued" || state === "working"); i++) {
          await wait(100)
          state = (await client.call("job.get", { job: id })).state
        }
      }
      // Stopped, so that they are finished jobs for the newest-first list.
      for (const id of ids) await client.call("job.stop", { job: id })

      const renamed = await client.call("job.rename", { job: ids[0]!, title: "  Renamed job  " })
      expect(renamed.title).toBe("Renamed job")
      expect((await client.call("job.get", { job: ids[0]! })).title).toBe("Renamed job")
      await expect(client.call("job.rename", { job: ids[0]!, title: "   " })).rejects.toThrow()

      const newest = { all: true, order: "newest" as const, state: FINISHED }
      const first = await client.call("job.list", { ...newest, limit: 2 })
      expect(first.map((job) => job.id)).toEqual([ids[2]!, ids[1]!])
      const rest = await client.call("job.list", { ...newest, limit: 2, after: first.at(-1)!.id })
      expect(rest.map((job) => job.id)).toEqual([ids[0]!])
      expect(rest[0]!.title).toBe("Renamed job")
      expect(await client.call("job.list", { all: false })).toEqual([])
    } finally {
      await client.close()
      // The backend outlives its clients: stop what was started with this folder, and nothing else.
      spawnSync("pkill", ["-f", root])
      await rm(root, { recursive: true, force: true })
    }
  },
  90_000,
)
