import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { chmod, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { connect } from "@yukioshi/agents"

// The real backend with the fake agent. Runs only when the variables of the other real tests are set.
const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

test.skipIf(!enabled || process.platform !== "linux")(
  "an agent job cannot read service.json in a moved config folder",
  async () => {
    // Not below /tmp, which the sandbox replaces for a job anyway: the hiding itself is what is tested.
    const root = await mkdtemp(path.join(process.env.YUKIOSHI_REAL_ROOT ?? tmpdir(), "yukioshi-real-"))
    const [moved, open, project] = ["moved-config", "not-hidden", "project"].map((name) => path.join(root, name))
    for (const dir of [moved!, open!, project!, path.join(root, "data")]) await mkdir(dir, { recursive: true })
    await writeFile(path.join(moved!, "service.json"), "fake-server-password")
    await writeFile(path.join(open!, "plain.txt"), "control")
    const claude = path.join(root, "claude")
    await copyFile(FAKE!, path.join(root, "claude-real"))
    // The agent program reads both files from inside its job, then behaves as the fake agent.
    await writeFile(
      claude,
      `#!/bin/sh
cat "${moved}/service.json" "${open}/plain.txt" > "${project}/seen" 2>/dev/null
exec "${root}/claude-real" "$@"
`,
    )
    await chmod(claude, 0o755)
    await chmod(path.join(root, "claude-real"), 0o755)
    const before = process.env.YUKIOSHI_CONFIG_DIR
    delete process.env.YUKIOSHI_CONFIG_DIR
    const options = { dataDir: path.join(root, "data"), program: BACKEND!, programs: { claude }, sandbox: true, keepRunning: true }
    let client: Awaited<ReturnType<typeof connect>> | undefined
    try {
      // The backend starts without the variable, so only this client's hello can name the moved folder.
      await (await connect(options)).close()
      process.env.YUKIOSHI_CONFIG_DIR = moved
      client = await connect(options)
      const job = await client.call("job.start", { agent: "claude", prompt: "hello", cwd: project! })
      let state = "queued"
      for (let i = 0; i < 300 && !["idle", "done", "failed"].includes(state); i++) {
        await new Promise((resolve) => setTimeout(resolve, 100))
        state = (await client.call("job.get", { job: job.id })).state
      }
      const seen = await readFile(path.join(project!, "seen"), "utf8")
      expect(seen).toBe("control")
    } finally {
      await client?.close()
      if (before === undefined) delete process.env.YUKIOSHI_CONFIG_DIR
      else process.env.YUKIOSHI_CONFIG_DIR = before
      // The backend outlives its clients: stop what was started with this folder, and nothing else.
      spawnSync("pkill", ["-f", root])
      await rm(root, { recursive: true, force: true })
    }
  },
  60_000,
)
