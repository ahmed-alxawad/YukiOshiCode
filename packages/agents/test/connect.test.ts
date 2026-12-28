import { Global, serverFolders } from "@yukioshi/util/global"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { connect } from "../src/connect"
import { AgentsError } from "../src/errors"
import { PROTOCOL_VERSION } from "../src/protocol"
import { NO_SANDBOX_WARNING } from "../src/session"
import type { SettingsNotice } from "../src/settings"
import { socketPath } from "../src/socket"
import { startFakeBackend, type FakeBackend } from "../src/testing"
import type { ConnectOptions } from "../src/api"
import { fakeProgram, finishStartedBackend, makeDataDir, removeDataDir } from "./helpers"
import type { AgentsClient } from "../src/api"
import type { Event } from "../src/types"

let dataDir: string
let backend: FakeBackend | undefined
const clients: AgentsClient[] = []

beforeEach(async () => {
  dataDir = await makeDataDir()
})

afterEach(async () => {
  for (const client of clients.splice(0)) await client.close()
  await backend?.close()
  backend = undefined
  await removeDataDir(dataDir)
})

function serve(options: Omit<Parameters<typeof startFakeBackend>[0], "socket"> = {}) {
  return startFakeBackend({ socket: socketPath(dataDir), ...options }).then((started) => {
    backend = started
    return started
  })
}

async function open(options: Partial<ConnectOptions> = {}): Promise<AgentsClient> {
  const client = await connect({ dataDir, startIfMissing: false, ...options })
  clients.push(client)
  return client
}

function event(seq: number, job = "job-1"): Event {
  return { seq, job, time: 1000 + seq, type: "text", delta: `part ${seq}` }
}

describe("connect to a running backend", () => {
  test("says hello and then answers calls", async () => {
    await serve({ handlers: { "agents.list": () => [] } })
    const client = await open()
    expect(await client.call("agents.list", {})).toEqual([])
    expect(backend?.calls.map((call) => call.method)).toEqual(["hello", "agents.list"])
    expect(backend?.calls[0]?.params).toEqual({ protocol_version: PROTOCOL_VERSION, hide_folders: serverFolders() })
  })

  test("matches several calls in flight to their own answers", async () => {
    await serve({ handlers: { "job.get": (params) => ({ id: (params as { job: string }).job }) } })
    const client = await open()
    const ids = ["a", "b", "c", "d", "e"]
    const answers = await Promise.all(ids.map((job) => client.call("job.get", { job })))
    expect(answers.map((answer) => answer.id)).toEqual(ids)
  })

  test("passes on a backend error with its code and message", async () => {
    await serve({
      handlers: {
        "job.stop": () => {
          throw new Error("no such job")
        },
      },
    })
    const client = await open()
    const error = await client.call("job.stop", { job: "missing" }).catch((caught: unknown) => caught)
    expect(error).toBeInstanceOf(AgentsError)
    expect((error as AgentsError).code).toBe("rpc")
    expect((error as AgentsError).message).toBe("no such job")
  })

  test("reconnects for the next call after the connection drops", async () => {
    const started = await serve({ handlers: { "agents.list": () => [] } })
    const client = await open()
    await client.call("agents.list", {})
    started.dropConnections()
    await Bun.sleep(50)
    expect(await client.call("agents.list", {})).toEqual([])
    expect(started.calls.filter((call) => call.method === "hello")).toHaveLength(2)
  })

  test("keeps the events in order and goes on after a dropped connection", async () => {
    const started = await serve()
    const client = await open()
    started.emit(event(1))
    started.emit(event(2))
    const stream = client.events()[Symbol.asyncIterator]()
    expect((await stream.next()).value?.seq).toBe(1)
    expect((await stream.next()).value?.seq).toBe(2)
    started.emit(event(3))
    expect((await stream.next()).value?.seq).toBe(3)
    started.dropConnections()
    started.emit(event(4))
    expect((await stream.next()).value?.seq).toBe(4)
    started.emit(event(5))
    expect((await stream.next()).value?.seq).toBe(5)
    await stream.return?.()
  })

  test("ends an open event stream when the client closes", async () => {
    await serve()
    const client = await open()
    const stream = client.events()[Symbol.asyncIterator]()
    const pending = stream.next()
    await client.close()
    expect((await pending).done).toBe(true)
  })

  test("refuses to start a backend when told not to", async () => {
    const error = await connect({ dataDir, startIfMissing: false }).catch((caught: unknown) => caught)
    expect((error as AgentsError).code).toBe("not_running")
  })

  test("refuses a backend that speaks a newer protocol", async () => {
    await serve({ protocol: PROTOCOL_VERSION + 1 })
    const error = await open().catch((caught: unknown) => caught)
    expect((error as AgentsError).code).toBe("version")
  })
})

describe("start the backend", () => {
  // Starts a #!/bin/sh program, which Windows cannot run.
  test.skipIf(process.platform === "win32")("starts the program given, then connects to it", async () => {
    const program = fakeProgram(dataDir)
    const client = await open({ program, startIfMissing: true })
    const [first] = (await client.call("agents.list", {})) as unknown as { pid: number }[]
    expect(first?.pid).toBeGreaterThan(0)
    await client.close()
    await finishStartedBackend(dataDir)
  })

  test("warns and refuses job starts from a backend that does not hide the folders, but still lists jobs", async () => {
    const warnings: SettingsNotice[][] = []
    const fake = await serve({ hidesFolders: false, handlers: { "job.list": () => [{ id: "job-1", state: "done" }] } })
    const client = await open({ onSettings: (notices) => warnings.push([...notices]) })
    expect((await client.call("job.list", { all: true })) as unknown).toEqual([{ id: "job-1", state: "done" }])
    const refused = await client.call("job.start", {} as never).catch((caught: unknown) => caught)
    expect((refused as AgentsError).code).toBe("no_sandbox")
    expect((refused as AgentsError).message).toContain("sandbox")
    expect(fake.calls.some((call) => call.method === "job.start")).toBe(false)
    expect(warnings.flat()).toEqual([{ kind: "refused", message: NO_SANDBOX_WARNING }])
  })

  test("starts jobs from such a backend when the user turned the agent sandbox off", async () => {
    const warnings: SettingsNotice[][] = []
    const fake = await serve({ hidesFolders: false, handlers: { "job.start": () => ({ id: "job-2", state: "queued" }) } })
    const client = await open({ sandbox: false, onSettings: (notices) => warnings.push([...notices]) })
    expect((await client.call("job.start", {} as never)) as unknown).toEqual({ id: "job-2", state: "queued" })
    expect(fake.calls.some((call) => call.method === "job.start")).toBe(true)
    expect(warnings.flat()).toEqual([])
  })

  test("names the moved config folder of YUKIOSHI_CONFIG_DIR", async () => {
    const before = process.env.YUKIOSHI_CONFIG_DIR
    process.env.YUKIOSHI_CONFIG_DIR = `${dataDir}/moved-config`
    const fake = await serve()
    try {
      await open()
      const sent = (fake.calls[0]?.params as { hide_folders: string[] }).hide_folders
      expect(sent).toContain(`${dataDir}/moved-config`)
      expect(sent).toContain(Global.Path.state)
    } finally {
      if (before === undefined) delete process.env.YUKIOSHI_CONFIG_DIR
      else process.env.YUKIOSHI_CONFIG_DIR = before
    }
  })

  // Starts a #!/bin/sh program, which Windows cannot run.
  test.skipIf(process.platform === "win32")("asks an older backend to finish and starts the new one", async () => {
    const old = await serve({ protocol: PROTOCOL_VERSION - 1 })
    const program = fakeProgram(dataDir)
    const client = await open({ program, startIfMissing: true })
    expect(old.finished).toBe(true)
    const [first] = (await client.call("agents.list", {})) as unknown as { pid: number }[]
    expect(first?.pid).toBeGreaterThan(0)
    await client.close()
    await finishStartedBackend(dataDir)
  })

  test("names the program path when it does not exist", async () => {
    const error = await open({ program: `${dataDir}/no-such-program`, startIfMissing: true }).catch(
      (caught: unknown) => caught,
    )
    expect((error as AgentsError).code).toBe("program")
    expect((error as AgentsError).message).toContain("no-such-program")
  })
})
