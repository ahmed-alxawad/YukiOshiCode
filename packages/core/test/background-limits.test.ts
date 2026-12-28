import { describe, expect, test } from "bun:test"
import { BackgroundShellLimits } from "@yukioshi/core/shell/background-limits"
import type { Entry } from "@yukioshi/schema/config"
import { Effect } from "effect"

const documents = (background_shell: Record<string, unknown>) =>
  [{ type: "document", info: { background_shell } }] as unknown as readonly Entry[]

describe("background shell limits", () => {
  test("are off with no flag and no config, with the default limits", () => {
    expect(BackgroundShellLimits.settings(false, [])).toEqual({
      enabled: false,
      maxJobs: 4,
      maxMs: 30 * 60_000,
      runWaitMs: 60_000,
    })
  })

  test("the flag turns them on", () => {
    expect(BackgroundShellLimits.settings(true, []).enabled).toBe(true)
  })

  test("the config key turns them on and sets each limit", () => {
    expect(
      BackgroundShellLimits.settings(false, documents({ enabled: true, max_jobs: 2, max_minutes: 5, run_wait_seconds: 0 })),
    ).toEqual({ enabled: true, maxJobs: 2, maxMs: 300_000, runWaitMs: 0 })
  })

  test("a config key without enabled keeps them off", () => {
    expect(BackgroundShellLimits.settings(false, documents({ max_jobs: 2 })).enabled).toBe(false)
  })

  test("admit refuses one more command at the limit and names the way out", async () => {
    const ok = await Effect.runPromise(BackgroundShellLimits.admit(3, 4))
    expect(ok).toBeUndefined()
    const refusal = await Effect.runPromise(Effect.flip(BackgroundShellLimits.admit(4, 4)))
    expect(refusal.message).toContain("job_stop")
  })

  test("runningIn counts only the running shell jobs of that session", () => {
    const jobs = [
      { kind: "shell", status: "running", sessionID: "ses_a" },
      { kind: "shell", status: "completed", sessionID: "ses_a" },
      { kind: "shell", status: "running", sessionID: "ses_b" },
      { kind: "subagent", status: "running", sessionID: "ses_a" },
    ]
    expect(BackgroundShellLimits.runningIn(jobs, "ses_a")).toBe(1)
    expect(BackgroundShellLimits.runningIn(jobs, "ses_c")).toBe(0)
  })
})
