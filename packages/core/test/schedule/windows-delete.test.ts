import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test"
import { syncSystemSchedule, type SystemScheduleOptions } from "../../src/schedule/system"
import type { ScheduleJob } from "../../src/schedule/store"

// A removed job is synced as disabled, so the Windows path only deletes its task. schtasks is replaced by a
// stand-in here: the real one must never run in a test.
const DISABLED: ScheduleJob = {
  id: "abcd1234",
  name: "daily",
  cron: "0 9 * * *",
  prompt: "summarize",
  directory: "/tmp",
  auto: true,
  enabled: false,
  createdAt: 1,
}

const LISTED = `"\\YukiOshi\\${DISABLED.id}","N/A","Ready"`
const WIN: SystemScheduleOptions = { platform: "win32" }

function fakeProcess(exitCode: number, stdout: string, stderr: string): never {
  return {
    exited: Promise.resolve(exitCode),
    stdout: new Response(stdout).body,
    stderr: new Response(stderr).body,
  } as never
}

describe("deleting a Windows task", () => {
  let spawn: ReturnType<typeof spyOn> | undefined
  let calls: string[][]
  let deleteResult: { exitCode: number; stderr: string }
  let listResult: { exitCode: number; stdout: string }

  beforeEach(() => {
    calls = []
    deleteResult = { exitCode: 0, stderr: "" }
    listResult = { exitCode: 0, stdout: "" }
    spawn = spyOn(Bun, "spawn").mockImplementation(((cmd: string[]) => {
      if (!/(^|[\\/])schtasks\.exe$/i.test(cmd[0])) throw new Error(`unexpected program in test: ${cmd[0]}`)
      calls.push(cmd.slice(1))
      if (cmd[1] === "/Query") return fakeProcess(listResult.exitCode, listResult.stdout, "")
      return fakeProcess(deleteResult.exitCode, "", deleteResult.stderr)
    }) as never)
  })

  afterEach(() => {
    spawn?.mockRestore()
  })

  test("succeeds when schtasks deletes the task", async () => {
    await syncSystemSchedule([DISABLED], WIN)

    expect(calls).toEqual([["/Delete", "/TN", `YukiOshi\\${DISABLED.id}`, "/F"]])
  })

  test("reports a refused delete while the task is still listed", async () => {
    deleteResult = { exitCode: 1, stderr: "ERROR: Access is denied." }
    listResult = { exitCode: 0, stdout: LISTED }

    await expect(syncSystemSchedule([DISABLED], WIN)).rejects.toThrow("Access is denied")
  })

  test("treats a refused delete as reported when the task list cannot be read", async () => {
    deleteResult = { exitCode: 1, stderr: "ERROR: Access is denied." }
    listResult = { exitCode: 1, stdout: "" }

    await expect(syncSystemSchedule([DISABLED], WIN)).rejects.toThrow("Access is denied")
  })

  test("counts a task that is no longer listed as already deleted", async () => {
    deleteResult = { exitCode: 1, stderr: "ERROR: The system cannot find the file specified." }
    listResult = { exitCode: 0, stdout: `"\\Other\\task","N/A","Ready"` }

    await expect(syncSystemSchedule([DISABLED], WIN)).resolves.toBeUndefined()
  })
})
