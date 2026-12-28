import { afterEach, expect, test } from "bun:test"
import { spawn, type ChildProcess } from "node:child_process"
import { mkdtemp, rm, stat, utimes, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { NodeFileSystem } from "@effect/platform-node"
import { Effect } from "effect"
import { Service as EffectService } from "../src/effect/service"
import { Service as PromiseService } from "../src/promise/service"
import { processMark, startTime } from "../src/process-start"
import { probeResult } from "../src/service-probe"

const cleanup: Array<() => unknown> = []
afterEach(async () => {
  for (const undo of cleanup.splice(0).reverse()) await undo()
})

/** A program that is not the service but has the pid of the registration, written `age` ms before it started. */
async function registeredProgram(age: number, started?: string) {
  const folder = await mkdtemp(join(tmpdir(), "service-process-"))
  cleanup.push(() => rm(folder, { recursive: true, force: true }))
  const program = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" })
  cleanup.push(() => program.kill("SIGKILL"))
  const file = join(folder, "service.json")
  // Port 9 (discard) has no listener: like a crashed service, it does not answer.
  await writeFile(file, JSON.stringify({ url: "http://127.0.0.1:9", pid: program.pid, password: "secret", started }))
  const written = new Date(Date.now() - age)
  await utimes(file, written, written)
  return { file, program }
}

const running = (program: ChildProcess) => program.exitCode === null && program.signalCode === null
const missing = (file: string) =>
  stat(file).then(
    () => false,
    () => true,
  )
const clients = {
  Effect: (file: string) => Effect.runPromise(EffectService.stop({ file }).pipe(Effect.provide(NodeFileSystem.layer))),
  Promise: (file: string) => PromiseService.stop({ file }),
}

for (const [name, stop] of Object.entries(clients)) {
  test(`${name} client: stop leaves a program alone that got the pid of a crashed service`, async () => {
    const { file, program } = await registeredProgram(0, "another process")
    await stop(file)
    expect(running(program)).toBe(true)
    expect(await missing(file)).toBe(true)
  }, 30_000)

  // A registration of an earlier version has no mark; its age tells, but not quickly on Windows.
  test.skipIf(process.platform === "win32")(
    `${name} client: stop recognizes a later program by its start`,
    async () => {
      const { file, program } = await registeredProgram(60 * 60 * 1000)
      await stop(file)
      expect(running(program)).toBe(true)
      expect(await missing(file)).toBe(true)
    },
    30_000,
  )

  test(`${name} client: stop still ends a service that does not answer`, async () => {
    const { file, program } = await registeredProgram(0)
    const ended = new Promise((resolve) => program.once("exit", resolve))
    await stop(file)
    await ended
    expect(running(program)).toBe(false)
    expect(await missing(file)).toBe(true)
  }, 30_000)
}

test.skipIf(process.platform === "win32")("tells when a process started", async () => {
  const before = Date.now()
  const { program } = await registeredProgram(0)
  const started = await startTime(program.pid!)
  expect(Math.abs(started! - before)).toBeLessThan(5_000)
})

test.skipIf(process.platform === "win32")("sends no password when the pid belongs to a later process", async () => {
  const passwords: Array<string | null> = []
  const server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch(request) {
      passwords.push(request.headers.get("authorization"))
      return Response.json({ version: "1", pid: process.pid })
    },
  })
  cleanup.push(() => server.stop(true))
  const info = { url: server.url.href, pid: process.pid, version: "1", password: "secret" }

  expect((await probeResult({ ...info, started: "an earlier process" })).service).toBeUndefined()
  expect(passwords).toEqual([])
  expect((await probeResult({ ...info, started: await processMark(process.pid) })).service?.state).toBe("ready")
  expect(passwords).toHaveLength(1)
})

test("a mark stays the same and differs between processes on Linux", async () => {
  const { program } = await registeredProgram(0)
  const mark = await processMark(program.pid!)
  expect(mark).toBeString()
  expect(await processMark(program.pid!)).toBe(mark)
  if (process.platform === "linux") expect(await processMark(process.pid)).not.toBe(mark)
})
