import { expect, test } from "bun:test"
import { probeResult } from "../src/service-probe"

// What a stranger's program on the registered port would see.
async function probeWith(pid: number) {
  const seen: Array<string | null> = []
  using server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch(request) {
      seen.push(request.headers.get("authorization"))
      return Response.json({ version: "test", pid })
    },
  })
  const result = await probeResult({ url: server.url.href, version: "test", pid, password: "secret" })
  return { seen, result }
}

test("the password is not sent when the registered process has ended", async () => {
  const ended = Bun.spawn([process.execPath, "--version"], { stdout: "ignore" })
  await ended.exited
  const { seen, result } = await probeWith(ended.pid)
  expect(seen).toEqual([])
  expect(result).toEqual({ service: undefined, timedOut: false })
})

test.skipIf(process.platform === "win32" || process.getuid?.() === 0)(
  "the password is not sent when the registered process belongs to another user",
  async () => {
    // Process 1 is the system's own.
    expect((await probeWith(1)).seen).toEqual([])
  },
)

test("a running service of this user is recognized", async () => {
  const { seen, result } = await probeWith(process.pid)
  expect(seen).toHaveLength(1)
  expect(result.service?.state).toBe("ready")
})
