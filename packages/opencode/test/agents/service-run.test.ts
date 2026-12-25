import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { EventEmitter } from "events"
import fs from "fs/promises"
import os from "os"
import path from "path"
import type { spawn } from "child_process"
import { backendRunning, runBackendForeground, runService, type ServiceRunDeps } from "../../src/agents/service-run"

let root: string

beforeEach(async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "yuki-service-run-"))
})

afterEach(async () => {
  await fs.rm(root, { recursive: true, force: true })
})

function deps(running: boolean[], overrides: Partial<ServiceRunDeps> = {}) {
  const log: string[] = []
  const sleeps: number[] = []
  const installs: string[] = []
  const starts: Array<[string, string]> = []
  const answers = [...running]
  const value: ServiceRunDeps = {
    isRunning: async () => answers.shift() ?? false,
    install: async (dataDir) => {
      installs.push(dataDir)
      return "/data/agents/bin/yukioshi-agentd-abc"
    },
    runForeground: async (program, dataDir) => {
      starts.push([program, dataDir])
      return 0
    },
    sleep: async (ms) => {
      sleeps.push(ms)
    },
    log: (line) => log.push(line),
    ...overrides,
  }
  return { value, log, sleeps, installs, starts }
}

describe("runService", () => {
  test("starts the backend when none runs, and returns its exit code", async () => {
    const fixture = deps([false], { runForeground: async () => 4 })
    expect(await runService("/data", fixture.value)).toBe(4)
    expect(fixture.installs).toEqual(["/data"])
  })

  test("waits while another backend runs, says so once, and starts its own when that one ends", async () => {
    const fixture = deps([true, true, false])
    await runService("/data", fixture.value)
    expect(fixture.sleeps).toEqual([30_000, 30_000])
    expect(fixture.log).toHaveLength(1)
    expect(fixture.log[0]).toContain("starts its own when that one ends")
    expect(fixture.starts).toEqual([["/data/agents/bin/yukioshi-agentd-abc", "/data"]])
  })

  test("does not install or start anything while another backend runs", async () => {
    const fixture = deps([true, true, true, false])
    await runService("/data", fixture.value)
    expect(fixture.installs).toHaveLength(1)
    expect(fixture.starts).toHaveLength(1)
  })
})

describe("backendRunning", () => {
  test("is false when no backend has a socket in the data folder", async () => {
    expect(await backendRunning(path.join(root, "empty-data"))).toBe(false)
  })
})

// A child process that the test controls: it records the signals it is sent and ends when told to.
class FakeChild extends EventEmitter {
  readonly signals: string[] = []
  kill(signal: string): boolean {
    this.signals.push(signal)
    return true
  }
}

function startWith(child: FakeChild, seen: string[][] = []): typeof spawn {
  return ((_program: string, args: string[]) => {
    seen.push(args)
    return child
  }) as unknown as typeof spawn
}

describe("runBackendForeground", () => {
  test("runs the backend with its data folder and keeps it running", async () => {
    const seen: string[][] = []
    const child = new FakeChild()
    const running = runBackendForeground("/opt/yukioshi-agentd", "/data", startWith(child, seen))
    child.emit("exit", 0, null)
    expect(await running).toBe(0)
    expect(seen).toEqual([["--data-dir", "/data", "--keep-running"]])
  })

  test("resolves with the exit code the backend ends with", async () => {
    const child = new FakeChild()
    const running = runBackendForeground("/opt/yukioshi-agentd", "/data", startWith(child))
    child.emit("exit", 3, null)
    expect(await running).toBe(3)
  })

  test("a backend ended by a signal counts as a failure, so the service restarts it", async () => {
    const child = new FakeChild()
    const running = runBackendForeground("/opt/yukioshi-agentd", "/data", startWith(child))
    child.emit("exit", null, "SIGKILL")
    expect(await running).toBe(1)
  })

  test("passes a stop signal on to the backend until it has ended", async () => {
    const child = new FakeChild()
    const signals = new EventEmitter()
    const running = runBackendForeground("/opt/yukioshi-agentd", "/data", startWith(child), signals)
    signals.emit("SIGTERM")
    expect(child.signals).toEqual(["SIGTERM"])
    child.emit("exit", 0, null)
    expect(await running).toBe(0)
    expect(signals.listenerCount("SIGTERM")).toBe(0)
  })

  test("a program that cannot run is reported with its path", async () => {
    const child = new FakeChild()
    const running = runBackendForeground("/missing/yukioshi-agentd", "/data", startWith(child))
    child.emit("error", new Error("spawn ENOENT"))
    await expect(running).rejects.toThrow("The agent backend could not run (/missing/yukioshi-agentd): spawn ENOENT")
  })
})
