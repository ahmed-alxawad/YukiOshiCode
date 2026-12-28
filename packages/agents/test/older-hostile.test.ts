import { afterEach, expect, test } from "bun:test"
import { type ChildProcess, spawn } from "node:child_process"
import { mkdir, mkdtemp, realpath, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import type { Connection } from "../src/connection"
import { AgentsError } from "../src/errors"
import { busyJobs, endBackend, isBackendOf } from "../src/older"

// Backends started by these tests: a script named like the backend, which keeps running until it is ended.
const started: ChildProcess[] = []
const roots: string[] = []

afterEach(async () => {
  for (const child of started.splice(0)) child.kill("SIGKILL")
  for (const root of roots.splice(0)) await rm(root, { recursive: true, force: true })
})

async function fakeBackend(dataDir: string): Promise<ChildProcess> {
  const script = path.join(dataDir, "..", "bin", "yukioshi-agentd")
  await mkdir(path.dirname(script), { recursive: true })
  await writeFile(script, "setInterval(() => {}, 1000)\n")
  const child = spawn(process.execPath, [script, "--data-dir", dataDir], { stdio: "ignore" })
  started.push(child)
  await new Promise((resolve) => setTimeout(resolve, 300))
  return child
}

const exited = (child: ChildProcess) =>
  child.exitCode !== null || child.signalCode !== null
    ? Promise.resolve()
    : new Promise<void>((resolve) => child.once("exit", () => resolve()))

async function tempRoot(): Promise<string> {
  const root = await mkdtemp(path.join(tmpdir(), "yo-older-"))
  roots.push(root)
  return realpath(root)
}

test("endBackend ends the backend of a folder given by a symlink, and not the one of another folder", async () => {
  const root = await tempRoot()
  const data = path.join(root, "data")
  const other = path.join(root, "other")
  await mkdir(data, { recursive: true })
  await mkdir(other, { recursive: true })
  const link = path.join(root, "data-link")
  await symlink(data, link)
  const mine = await fakeBackend(data)
  const theirs = await fakeBackend(other)

  expect(await endBackend(link)).toBe(true)
  await exited(mine)
  expect(theirs.exitCode).toBeNull()
  expect(theirs.signalCode).toBeNull()
})

test("endBackend matches a relative spelling of the data folder", async () => {
  const root = await tempRoot()
  const data = path.join(root, "rel-data")
  await mkdir(data, { recursive: true })
  const child = await fakeBackend(data)
  const relative = path.relative(process.cwd(), data)
  expect(path.isAbsolute(relative)).toBe(false)

  expect(await endBackend(relative)).toBe(true)
  await exited(child)
})

test("endBackend ends the backend of a data folder whose path has spaces", async () => {
  const root = await tempRoot()
  const data = path.join(root, "my data")
  await mkdir(data, { recursive: true })
  const child = await fakeBackend(data)

  expect(await endBackend(data)).toBe(true)
  await exited(child)
})

test("isBackendOf matches a data folder with spaces, followed by the end of the line or an option", async () => {
  const folder = "/tmp/my data/folder"
  expect(await isBackendOf(`/usr/bin/bun /tmp/my data/bin/yukioshi-agentd --data-dir ${folder}`, folder)).toBe(true)
  expect(await isBackendOf(`/tmp/my data/bin/yukioshi-agentd --data-dir ${folder} --max-running 4`, folder)).toBe(true)
})

test("isBackendOf does not match another folder that starts the same way, or a folder followed by other text", async () => {
  expect(await isBackendOf("bun /x/yukioshi-agentd --data-dir /a/data2", "/a/data")).toBe(false)
  expect(await isBackendOf("bun /x/yukioshi-agentd --data-dir /a/data other", "/a/data")).toBe(false)
  expect(await isBackendOf("bun /x/yukioshi-agentd --data-dir /a/data --max-running 4", "/a/data")).toBe(true)
})

test("isBackendOf does not match a process that is not a backend", async () => {
  expect(await isBackendOf("/usr/bin/bun /tmp/server.js --data-dir /tmp/my data", "/tmp/my data")).toBe(false)
  expect(await isBackendOf("/usr/bin/yukioshi-agentd --data-dir", "/tmp/my data")).toBe(false)
})

test("endBackend reports false when no backend of the folder runs", async () => {
  const root = await tempRoot()
  expect(await endBackend(path.join(root, "nobody-here"))).toBe(false)
})

test("a refusal of job.list from an agent's job is said in words the user can act on", async () => {
  const refused = new AgentsError("rpc", "forbidden", { rpcCode: -32002, rpcData: undefined })
  const connection = { call: async () => Promise.reject(refused) } as unknown as Connection

  const error = await busyJobs(connection).then(
    () => undefined,
    (caught: unknown) => caught,
  )
  expect(error).toBeInstanceOf(AgentsError)
  expect((error as AgentsError).message).toContain("started by an agent job")
  expect((error as AgentsError).message).toContain("your own terminal")
})
