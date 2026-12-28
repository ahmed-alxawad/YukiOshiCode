// A backend that is closing (after server.finish) can still accept a connection, and then cut it before the greeting is
// answered. The client must not fail with connection_lost: it waits until that backend has gone and starts the current one.
import { describe, expect, test } from "bun:test"
import { chmodSync, existsSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { createServer } from "node:net"
import { connect } from "../src/connect"
import { socketPath } from "../src/socket"
import { fakeProgram, finishStartedBackend, makeDataDir, removeDataDir } from "./helpers"

/** A program whose first start exits as a backend does when the closing one still holds its store. */
function busyFirstProgram(dataDir: string): string {
  const once = join(dataDir, "started-once")
  const script = join(dataDir, "busy-first-yukioshi-agentd")
  writeFileSync(
    script,
    `#!/bin/sh\nif [ -e "${once}" ]; then exec "${fakeProgram(dataDir)}" "$@"; fi\n` +
      `touch "${once}"\necho "the agent store is in use by another backend" >&2\nexit 1\n`,
  )
  chmodSync(script, 0o755)
  return script
}

// Both tests start a #!/bin/sh program, which Windows cannot run.
describe.skipIf(process.platform === "win32")("connect while the old backend is closing", () => {
  test("a greeting cut by a closing backend waits for it to go, then starts the current one", async () => {
    const dataDir = await makeDataDir()
    try {
      // Accepts the connection, cuts it on the first message (the hello), and stops listening: the closing backend.
      const closing = createServer((socket) => {
        socket.once("data", () => {
          socket.destroy()
          setTimeout(() => closing.close(), 0)
        })
      })
      await new Promise<void>((resolve) => closing.listen(socketPath(dataDir), resolve))

      const client = await connect({ dataDir, program: busyFirstProgram(dataDir), startIfMissing: true })
      const [first] = (await client.call("agents.list", {})) as unknown as { pid: number }[]
      expect(first?.pid).toBeGreaterThan(0)
      expect(existsSync(join(dataDir, "started-once"))).toBe(true)
      await client.close()
      await finishStartedBackend(dataDir)
    } finally {
      await removeDataDir(dataDir)
    }
  }, 30_000)

  test("close lets the calls already made answer, so a caller who did not wait does not fail unhandled", async () => {
    const dataDir = await makeDataDir()
    try {
      const client = await connect({ dataDir, program: fakeProgram(dataDir), startIfMissing: true, keepRunning: true })
      // Not awaited on purpose: the calls are still running when the client closes.
      const listed = client.call("agents.list", {})
      const jobs = client.call("job.list", { all: true })
      await client.close()
      expect(await listed).toBeDefined()
      expect(await jobs).toBeDefined()
      await finishStartedBackend(dataDir)
    } finally {
      await removeDataDir(dataDir)
    }
  }, 30_000)
})
