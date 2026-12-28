// Each connection to a running backend makes it use the user's safety settings (settings.apply when they differ), and
// tells the user what counts at once, from the next session, or after a restart.
import { afterEach, describe, expect, test } from "bun:test"
import { connect } from "../src/connect"
import { socketPath } from "../src/socket"
import { startFakeBackend, type FakeBackend } from "../src/testing"
import type { AgentsClient, ConnectOptions } from "../src/api"
import type { SettingsNotice } from "../src/settings"
import { makeDataDir, removeDataDir } from "./helpers"

let dataDir: string
let backend: FakeBackend | undefined
const clients: AgentsClient[] = []

afterEach(async () => {
  for (const client of clients.splice(0)) await client.close()
  await backend?.close()
  backend = undefined
  if (dataDir) await removeDataDir(dataDir)
})

// The backend's own defaults, as hello reports them when the user set nothing.
const defaults = () => ({
  agent_sandbox: "on",
  allow_hosts: [] as string[],
  env_keep: {} as Record<string, string[]>,
  programs: {} as Record<string, string>,
  max_running: 8,
  keep_running: false,
  require_agent_sandbox: false,
})

/** A running backend that reports `safety` at each hello and takes settings.apply into it, unless `refuse` says otherwise. */
async function serve(safety: Record<string, unknown> | undefined, refuse?: { code: number; message: string }) {
  dataDir = await makeDataDir()
  const handlers = {
    "settings.apply": (params: unknown) => {
      if (refuse) throw Object.assign(new Error(refuse.message), { rpcCode: refuse.code })
      Object.assign(safety!, params)
      return safety
    },
    "job.list": () => [],
  }
  backend = await startFakeBackend({ socket: socketPath(dataDir), safety, handlers })
  return backend
}

async function open(options: Partial<ConnectOptions> = {}): Promise<AgentsClient> {
  const client = await connect({ dataDir, startIfMissing: false, ...options })
  clients.push(client)
  return client
}

/** The options of a user who set nothing: what the clients pass, with the backend's defaults. */
const unset = { sandbox: true, allowHosts: [], envKeep: {}, programs: {}, maxRunning: 8, keepRunning: false }

const applied = (started: FakeBackend) => started.calls.filter((call) => call.method === "settings.apply")

describe("settings of a running backend", () => {
  test("sends nothing when the backend already has the settings, whatever the order or case of the hosts", async () => {
    const started = await serve({ ...defaults(), allow_hosts: [".a.example", "b.example"] })
    const notices: SettingsNotice[][] = []
    await open({ ...unset, allowHosts: ["B.Example", ".A.example"], onSettings: (list) => notices.push([...list]) })
    expect(applied(started)).toEqual([])
    expect(notices).toEqual([])
  })

  test("applies a looser change at once, says it counts from the next session, and sends nothing again", async () => {
    const started = await serve(defaults())
    const notices: SettingsNotice[][] = []
    await open({ ...unset, allowHosts: ["x.example"], onSettings: (list) => notices.push([...list]) })
    expect(applied(started).map((call) => call.params)).toEqual([
      { agent_sandbox: "on", allow_hosts: ["x.example"], env_keep: {}, programs: {}, max_running: 8, require_agent_sandbox: false },
    ])
    expect(notices).toEqual([[{ kind: "next_session" }]])
    await open({ ...unset, allowHosts: ["x.example"], onSettings: (list) => notices.push([...list]) })
    expect(applied(started)).toHaveLength(1)
    expect(notices).toHaveLength(1)
  })

  test("sends the revision, and after another client's change reads the new one and applies again", async () => {
    dataDir = await makeDataDir()
    const present = { ...defaults(), allow_hosts: ["other.example"] }
    const handlers = {
      "settings.apply": (params: unknown) => {
        if ((params as { revision: number }).revision !== 7)
          throw Object.assign(new Error("the settings changed since they were read"), {
            rpcCode: -32004,
            rpcData: { settings: present, revision: 7 },
          })
        return present
      },
    }
    backend = await startFakeBackend({ socket: socketPath(dataDir), safety: { ...defaults(), revision: 1 }, handlers })
    const notices: SettingsNotice[][] = []
    await open({ ...unset, allowHosts: ["x.example"], onSettings: (list) => notices.push([...list]) })
    expect(applied(backend).map((call) => (call.params as { revision: number }).revision)).toEqual([1, 7])
    // Compared with what the other client had set: its host goes, so this is the stricter kind of change.
    expect(notices.flat().map((notice) => notice.kind)).toEqual(["stricter", "next_session"])
  })

  test("a host dropped is stricter now, and an open terminal must be closed to use it", async () => {
    await serve({ ...defaults(), allow_hosts: ["x.example"] })
    const notices: SettingsNotice[][] = []
    await open({ ...unset, onSettings: (list) => notices.push([...list]) })
    expect(notices).toEqual([[{ kind: "stricter", terminals: true }]])
  })

  test("the sandbox turned on is stricter, with a terminal to close", async () => {
    await serve({ ...defaults(), agent_sandbox: "off" })
    const notices: SettingsNotice[][] = []
    await open({ ...unset, sandbox: true, onSettings: (list) => notices.push([...list]) })
    expect(notices).toEqual([[{ kind: "stricter", terminals: true }]])
  })

  test("a kept name dropped is stricter, and no terminal is affected", async () => {
    await serve({ ...defaults(), env_keep: { claude: ["AWS_PROFILE"] } })
    const notices: SettingsNotice[][] = []
    await open({ ...unset, onSettings: (list) => notices.push([...list]) })
    expect(notices).toEqual([[{ kind: "stricter", terminals: false }]])
  })

  test("an older backend without the fields is left alone and the connection works", async () => {
    const started = await serve(undefined)
    const notices: SettingsNotice[][] = []
    await open({ ...unset, allowHosts: ["x.example"], onSettings: (list) => notices.push([...list]) })
    expect(applied(started)).toEqual([])
    expect(notices).toEqual([])
  })

  test("a call from inside a job is not allowed to change the settings, and the command still works", async () => {
    const started = await serve(defaults(), { code: -32002, message: "not allowed from a job" })
    const notices: SettingsNotice[][] = []
    const client = await open({ ...unset, allowHosts: ["x.example"], onSettings: (list) => notices.push([...list]) })
    expect(applied(started)).toHaveLength(1)
    expect(notices).toEqual([])
    expect(client).toBeDefined()
  })

  test("a value the backend refuses is reported with its reason, and the connection still works", async () => {
    await serve(defaults(), { code: -32602, message: "the program of \"claude\" must be a name or a full path: x/y" })
    const notices: SettingsNotice[][] = []
    await open({ ...unset, allowHosts: ["x.example"], onSettings: (list) => notices.push([...list]) })
    expect(notices).toEqual([[{ kind: "refused", message: "the program of \"claude\" must be a name or a full path: x/y" }]])
  })

  test("a refused change that is stricter fails the connection: no session starts under the looser values", async () => {
    await serve({ ...defaults(), agent_sandbox: "off" }, { code: -32602, message: "the program of \"claude\" must be a name or a full path: x/y" })
    const notices: SettingsNotice[][] = []
    const attempt = open({ ...unset, sandbox: true, programs: { claude: "x/y" }, onSettings: (list) => notices.push([...list]) })
    await expect(attempt).rejects.toThrow(/stricter.*the program of "claude".*Fix the named setting/)
    expect(notices).toEqual([])
  })

  test("a reconnect of the client reads the settings as they are now, not those of the first connection", async () => {
    const started = await serve(defaults())
    let now: Partial<ConnectOptions> = { ...unset, allowHosts: ["x.example"] }
    const client = await open({ ...unset, allowHosts: ["x.example"], currentSettings: async () => now })
    expect(applied(started)).toHaveLength(1)
    // The user drops the host; the connection is lost, and the next call connects again with the settings of now.
    now = { ...unset, allowHosts: [] }
    started.dropConnections()
    await new Promise((resolve) => setTimeout(resolve, 300))
    await client.call("job.list", { all: true })
    expect(applied(started).map((call) => (call.params as { allow_hosts: string[] }).allow_hosts)).toEqual([["x.example"], []])
  })

  test("keep_running is not applied: a difference is reported as counting after a restart", async () => {
    const started = await serve(defaults())
    const notices: SettingsNotice[][] = []
    await open({ ...unset, keepRunning: true, onSettings: (list) => notices.push([...list]) })
    expect(applied(started)).toEqual([])
    expect(notices).toEqual([[{ kind: "keep_running", on: true }]])
  })

  test("a connection that gives no settings compares nothing", async () => {
    const started = await serve({ ...defaults(), allow_hosts: ["x.example"] })
    await open()
    expect(applied(started)).toEqual([])
  })
})

describe("protection of a running backend", () => {
  const start = (client: AgentsClient) => client.call("job.start", {} as never)
  const vm = { engine: "docker", image: "redis:7" } as const

  test("demanding the agent sandbox is applied as stricter; a backend that cannot report it starts no job", async () => {
    const started = await serve(defaults())
    const notices: SettingsNotice[][] = []
    await open({ ...unset, requireAgentSandbox: true, onSettings: (list) => notices.push([...list]) })
    expect(applied(started)[0]?.params).toMatchObject({ require_agent_sandbox: true })
    expect(notices).toEqual([[{ kind: "stricter", terminals: false }]])
    await started.close()
    const { require_agent_sandbox: _unknown, ...older } = defaults()
    await serve(older)
    const client = await open({ ...unset, requireAgentSandbox: true })
    await expect(start(client)).rejects.toThrow("too old")
  })

  test("a second client that does not demand the agent sandbox leaves the first one's demand in force", async () => {
    const started = await serve({ ...defaults(), require_agent_sandbox: true })
    const notices: SettingsNotice[][] = []
    const onSettings = (list: readonly SettingsNotice[]) => notices.push([...list])
    await open({ ...unset, onSettings })
    await open({ ...unset, requireAgentSandbox: false, onSettings })
    expect(applied(started)).toEqual([])
    expect(notices).toEqual([])
    // Another setting of the second client still counts, and is sent with the demand kept.
    await open({ ...unset, requireAgentSandbox: false, allowHosts: ["x.example"], onSettings })
    expect(applied(started).map((call) => call.params)).toMatchObject([{ require_agent_sandbox: true }])
    expect(notices).toEqual([[{ kind: "next_session" }]])
  })

  test("a backend without the asked container starts no job, and still lists them", async () => {
    for (const has of [{}, { agent_vm: "off" }, { agent_vm: "docker", vm_image: "other:1" }]) {
      await backend?.close()
      const started = await serve({ ...defaults(), ...has })
      const client = await open({ ...unset, vm })
      await expect(start(client)).rejects.toThrow("background_agents.vm")
      expect(await client.call("job.list", {})).toEqual([])
      expect(started.calls.filter((call) => call.method === "job.start")).toEqual([])
    }
  })

  test("settings tightened while connected are checked at the next job start, and unreadable ones refuse it", async () => {
    await serve({ ...defaults(), agent_vm: "off" })
    let now: (() => Promise<Partial<ConnectOptions>>) | undefined = async () => ({})
    const client = await open({ ...unset, currentSettings: () => now!() })
    now = async () => ({ vm })
    await expect(start(client)).rejects.toThrow("background_agents.vm")
    now = async () => {
      throw new Error("no settings")
    }
    await expect(start(client)).rejects.toThrow("no settings")
  })
})
