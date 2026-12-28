import { describe, expect, test } from "bun:test"
import path from "node:path"

const helper = path.join(import.meta.dir, "../src/util/io.ts")

// Runs readStdinIfReady in a child process whose stdin is a socket, as spawn gives it.
async function readInChild(write?: string) {
  const proc = Bun.spawn(
    [
      process.execPath,
      "-e",
      `const { readStdinIfReady } = await import(${JSON.stringify(helper)});
       const result = await readStdinIfReady(50);
       console.log(JSON.stringify(result ?? null));`,
    ],
    { stdin: "pipe", stdout: "pipe", stderr: "pipe" },
  )
  if (write !== undefined) {
    proc.stdin.write(write)
    await proc.stdin.end()
  }
  const exited = await Promise.race([proc.exited, Bun.sleep(5_000).then(() => "still waiting" as const)])
  if (exited === "still waiting") proc.kill()
  return {
    exited,
    stdout: (await new Response(proc.stdout).text()).trim(),
    stderr: await new Response(proc.stderr).text(),
  }
}

describe("readStdinIfReady", () => {
  // Windows gives a spawned program a pipe, which looks the same as a shell pipe: there all of it is awaited.
  test.skipIf(process.platform === "win32")("gives up on an open, silent stdin after the grace period", async () => {
    const result = await readInChild()
    expect(result.exited).toBe(0)
    expect(result.stdout).toBe("null")
  })

  test("reads data that arrives within the grace period", async () => {
    const result = await readInChild("extra context\n")
    expect(result.stderr).toBe("")
    expect(result.exited).toBe(0)
    expect(result.stdout).toBe(JSON.stringify("extra context\n"))
  })
})
