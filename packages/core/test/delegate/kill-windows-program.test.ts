import { expect, it } from "bun:test"
import { EventEmitter } from "events"
import type { ChildProcess } from "child_process"
import { killProcessTree } from "../../src/delegate/process"

// A bare "taskkill" is looked up in the current folder first on Windows, so the tree kill must name the System32 copy.
it("ends a Windows process tree with taskkill from System32, not by bare name", async () => {
  const calls: Array<{ command: string; args: string[] }> = []
  const spawnFn = ((command: string, args: string[]) => {
    calls.push({ command, args })
    const killer = new EventEmitter()
    queueMicrotask(() => killer.emit("close", 0))
    return killer
  }) as never
  const child = { pid: 4242 } as unknown as ChildProcess
  await killProcessTree(child, { platform: "win32", spawnFn, windowsDirectory: "C:\\Windows" })
  expect(calls).toEqual([{ command: "C:\\Windows\\System32\\taskkill.exe", args: ["/pid", "4242", "/T", "/F"] }])
})
