// What this client relies on in the backend's answers to hello, settings.apply and job.list, asked of the real
// backend, so that a drift between the two sides shows at once. Runs only with the variables of the real tests.
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { chmod, copyFile, mkdir, mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { connect } from "../src/connect"
import { Connection } from "../src/connection"
import { PROTOCOL_VERSION } from "../src/protocol"
import { safetyOfHello } from "../src/settings"
import { socketPath } from "../src/socket"
import type { JobInfo } from "../src/types"

const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

describe.skipIf(!enabled)("contract with the real backend", () => {
  let root: string
  let raw: Connection
  let greeting: Record<string, unknown>
  const ids: string[] = []
  const call = <T>(method: string, params: unknown) => raw.call(method, params, { timeoutMs: 10_000 }) as Promise<T>
  const list = async (params: Record<string, unknown>) =>
    (await call<JobInfo[]>("job.list", { all: true, ...params })).map((job) => job.id)

  beforeAll(async () => {
    root = await mkdtemp(path.join(tmpdir(), "yukioshi-real-"))
    const claude = path.join(root, "claude")
    const dataDir = path.join(root, "data")
    await mkdir(dataDir, { recursive: true })
    await copyFile(FAKE!, claude)
    await chmod(claude, 0o755)
    const client = await connect({ dataDir, program: BACKEND!, programs: { claude }, keepRunning: true })
    for (let i = 0; i < 3; i++) {
      ids.push((await client.call("job.start", { agent: "claude", prompt: "hello", cwd: root })).id)
      await new Promise((resolve) => setTimeout(resolve, 20))
    }
    await client.close()
    raw = await Connection.open(socketPath(dataDir), 5000)
    greeting = await call("hello", { protocol_version: PROTOCOL_VERSION, hide_folders: [path.join(root, "hidden")] })
  }, 30_000)

  afterAll(async () => {
    raw?.close()
    // Only the backend of this folder.
    spawnSync("pkill", ["-f", root])
    await rm(root, { recursive: true, force: true })
  })

  test("hello: version, that folders are hidden, the settings and their revision", () => {
    expect(greeting.protocol_version).toBe(PROTOCOL_VERSION)
    expect(greeting.hide_folders).toBe(true)
    expect(typeof greeting.revision).toBe("number")
    expect(typeof greeting.keep_running).toBe("boolean")
    expect(safetyOfHello(greeting)).toBeDefined()
  })

  test("hello: a relative folder is refused", async () => {
    const other = await Connection.open(socketPath(path.join(root, "data")), 5000)
    const error = await other
      .call("hello", { protocol_version: PROTOCOL_VERSION, hide_folders: ["relative"] }, { timeoutMs: 5000 })
      .catch((caught: unknown) => caught)
    other.close()
    expect(error).toMatchObject({ rpcCode: -32602 })
  })

  test("settings.apply: the next revision, and a stale one is refused with the present settings", async () => {
    const settings = { ...safetyOfHello(greeting)!, max_running: 3 }
    const before = greeting.revision as number
    const answer = await call<{ revision: number }>("settings.apply", { ...settings, revision: before })
    expect(answer.revision).toBe(before + 1)
    const stale = (await call("settings.apply", { ...settings, revision: before }).catch((caught: unknown) => caught)) as {
      rpcCode: number
      rpcData: { revision: number; settings: Record<string, unknown> }
    }
    expect(stale.rpcCode).toBe(-32004)
    expect(stale.rpcData.revision).toBe(before + 1)
    expect(safetyOfHello(stale.rpcData.settings)?.max_running).toBe(3)
  })

  test("job.list: pages oldest and newest first", async () => {
    expect(await list({ limit: 2 })).toEqual(ids.slice(0, 2))
    expect(await list({ limit: 2, after: ids[1] })).toEqual(ids.slice(2))
    expect(await list({ limit: 2, order: "newest" })).toEqual([ids[2]!, ids[1]!])
    expect(await list({ limit: 2, order: "newest", after: ids[1] })).toEqual([ids[0]!])
  })

  test("job.list: by state, and an unknown `after` is invalid params", async () => {
    const all = await call<JobInfo[]>("job.list", { all: true })
    const state = all[0]!.state
    const same = all.filter((job) => job.state === state).map((job) => job.id)
    expect(await list({ state: [state] })).toEqual(same)
    expect(await list({ state })).toEqual(same)
    expect(await list({ state: ["failed"] })).toEqual([])
    const error = await call("job.list", { all: true, limit: 2, after: "no-such-job" }).catch((caught: unknown) => caught)
    expect(error).toMatchObject({ rpcCode: -32602 })
  })
})
