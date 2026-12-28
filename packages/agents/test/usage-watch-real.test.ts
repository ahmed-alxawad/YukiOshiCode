// The usage watch against the real Rust backend. A fake `claude` (test/fixtures/fake-usage-claude.ts) answers the
// official usage request and reports the rate limits of a turn in the format Claude Code uses. The values come from a
// state file that the test changes. Needs a built program: set YUKIOSHI_AGENTD to its path (cargo build -p
// yukioshi-agentd). Without it the tests are skipped.
//
// Only fake agent programs are used, and HOME/XDG point to temporary folders: the backend reads the plan usage through
// the agent programs it finds, so a real sign-in must never be reachable from here. Run it through
// /var/tmp/yukioshi-work/iso.sh, which removes the real programs from the PATH.
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { connect } from "../src/connect"
import type { UsageUpdate } from "../src/types"
import { watchUsageStream } from "../src/usage-watch"
import { finishStartedBackend, makeDataDir, removeDataDir } from "./helpers"

const program = process.env.YUKIOSHI_AGENTD
const HOME_KEYS = ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"] as const
const FAKE_CLAUDE = join(import.meta.dir, "fixtures", "fake-usage-claude.ts")
const FIVE = "5 hours"
const FIVE_RESET = 1_798_203_600
const FIVE_RESET_NEXT = FIVE_RESET + 18_000

/**
 * The updates of a watch, in order. One pump reads the watch for as long as it runs, so that an update that comes after
 * a wait ends is kept for the next wait instead of being taken by a read nobody waits for.
 */
function reader(iterator: AsyncIterator<UsageUpdate>) {
  const queued: UsageUpdate[] = []
  let wake: (() => void) | undefined
  void (async () => {
    for (let result = await iterator.next(); !result.done; result = await iterator.next()) {
      queued.push(result.value)
      wake?.()
    }
    wake?.()
  })()
  return {
    /** The next update, or undefined when none comes in time. */
    async next(ms: number): Promise<UsageUpdate | undefined> {
      const deadline = Date.now() + ms
      while (queued.length === 0 && Date.now() < deadline) {
        await new Promise<void>((resolve) => {
          wake = resolve
          setTimeout(resolve, Math.max(0, deadline - Date.now()))
        })
        wake = undefined
      }
      return queued.shift()
    },
    /** Every update that comes in the given time. */
    async within(ms: number): Promise<UsageUpdate[]> {
      const out: UsageUpdate[] = []
      const end = Date.now() + ms
      for (let update = await this.next(end - Date.now()); update !== undefined; update = await this.next(end - Date.now())) {
        out.push(update)
      }
      return out
    },
  }
}

describe.skipIf(program === undefined)("the usage watch of the real backend", () => {
  let root: string
  let statePath: string
  let options: { program: string; programs: Record<string, string> }
  const saved: Record<string, string | undefined> = {}

  /** Sets the plan windows the fake reports: percent used and the reset time in seconds. */
  const setLimits = async (fiveUsed: number, fiveReset = FIVE_RESET) => {
    await writeFile(
      statePath,
      JSON.stringify({
        five_hour: { used: fiveUsed, resets: fiveReset },
        seven_day: { used: 50, resets: 1_798_243_200 },
      }),
    )
  }

  /** One job of the fake claude, which makes its turn report the limits at once. */
  const runJob = async (dataDir: string) => {
    const client = await connect({ dataDir, ...options, startIfMissing: true, keepRunning: true })
    try {
      await client.call("job.start", { agent: "claude", prompt: "hi", cwd: join(root, "work") })
    } finally {
      await client.close()
    }
  }

  beforeAll(async () => {
    root = await mkdtemp(join(tmpdir(), "yukioshi-usage-real-"))
    statePath = join(root, "state.json")
    // The job folder is not the home folder nor its parent: the backend refuses those.
    await mkdir(join(root, "work"))
    await setLimits(70)
    // The wrapper runs the fake with its state file, so that the test can change the values.
    const claude = join(root, "claude")
    await writeFile(claude, `#!/bin/sh\nexec "${process.execPath}" "${FAKE_CLAUDE}" "${statePath}" "$@"\n`)
    await chmod(claude, 0o755)
    const missing = join(root, "no-agent")
    options = { program: program!, programs: { claude, codex: missing, antigravity: missing, opencode: missing } }
    for (const key of HOME_KEYS) saved[key] = process.env[key]
    process.env.HOME = join(root, "home")
    process.env.XDG_CONFIG_HOME = join(root, "config")
    process.env.XDG_DATA_HOME = join(root, "data")
    process.env.XDG_STATE_HOME = join(root, "state")
    process.env.XDG_CACHE_HOME = join(root, "cache")
  })

  afterAll(async () => {
    for (const key of HOME_KEYS) {
      if (saved[key] === undefined) delete process.env[key]
      else process.env[key] = saved[key]
    }
    await rm(root, { recursive: true, force: true })
  })

  test("a passive watch gets a snapshot, and gets one again after the backend is restarted", async () => {
    const dataDir = await makeDataDir()
    const controller = new AbortController()
    try {
      const running = await connect({ dataDir, ...options, startIfMissing: true, keepRunning: true })
      await running.close()

      // Passive: the watch never starts a backend, and a restart is followed by a new connection.
      const watch = reader(watchUsageStream({ dataDir, startIfMissing: false }, { signal: controller.signal })[Symbol.asyncIterator]())
      expect((await watch.next(10_000))?.type).toBe("changed")

      await finishStartedBackend(dataDir)
      // Wait until the closing backend has gone: a connect that meets it while it closes fails (see the report).
      for (let attempt = 0; attempt < 50; attempt++) {
        const probe = await connect({ dataDir, startIfMissing: false }).catch((error: unknown) => error)
        const code = (probe as { code?: string }).code
        if (code === undefined || code === "not_running") break
        await Bun.sleep(100)
      }
      const restarted = await connect({ dataDir, ...options, startIfMissing: true, keepRunning: true })
      await restarted.close()

      // The watch reconnects after its backoff and yields a snapshot of the new backend.
      let again: UsageUpdate | undefined
      for (let attempt = 0; attempt < 4 && again === undefined; attempt++) again = await watch.next(3_000)
      expect(again?.type).toBe("changed")
    } finally {
      controller.abort()
      await finishStartedBackend(dataDir).catch(() => undefined)
      await removeDataDir(dataDir)
    }
  }, 60_000)

  test("values reach the watch, each notice comes once, a reset gives back, and nothing repeats after a restart", async () => {
    const dataDir = await makeDataDir()
    const controller = new AbortController()
    try {
      await setLimits(70)
      // The backend is started by a connection that keeps it running; the watch only follows it.
      const started = await connect({ dataDir, ...options, startIfMissing: true, keepRunning: true })
      await started.close()
      const watch = reader(watchUsageStream({ dataDir, startIfMissing: false }, { signal: controller.signal })[Symbol.asyncIterator]())
      const first = await watch.next(15_000)
      expect(first?.type).toBe("changed")
      if (first?.type !== "changed") throw new Error("no snapshot")
      const claudeReport = first.reports.find((report) => report.windows.length > 0)
      const five = claudeReport?.windows.find((window) => window.name === FIVE)
      expect(five?.percent_left).toBe(30)
      expect(five?.resets_at).toBe(FIVE_RESET * 1000)

      // A job's turn reports 15 % left: the value changes at once, and the 20 % notice comes once.
      await setLimits(85)
      await runJob(dataDir)
      const low = await watch.within(6_000)
      expect(low.some((update) => update.type === "changed" && update.reports.some((report) => report.windows.some((window) => window.name === FIVE && window.percent_left === 15)))).toBe(true)
      expect(low.filter((update) => update.type === "notice" && update.window === FIVE && update.level === "20")).toHaveLength(1)

      // The same value again: no second notice.
      await runJob(dataDir)
      expect((await watch.within(2_000)).filter((update) => update.type === "notice")).toEqual([])

      await setLimits(96)
      await runJob(dataDir)
      const five_percent = await watch.within(6_000)
      expect(five_percent.filter((update) => update.type === "notice" && update.level === "5")).toHaveLength(1)

      await setLimits(100)
      await runJob(dataDir)
      expect((await watch.within(6_000)).filter((update) => update.type === "notice" && update.level === "empty")).toHaveLength(1)

      // The reset: a new reset time with the window full again gives one "back" notice.
      await setLimits(10, FIVE_RESET_NEXT)
      await runJob(dataDir)
      const back = await watch.within(6_000)
      expect(back.filter((update) => update.type === "notice" && update.window === FIVE && update.level === "back")).toHaveLength(1)

      // Restart: the notices of the first reset period were kept, so the same low value again does not repeat them.
      await finishStartedBackend(dataDir)
      for (let attempt = 0; attempt < 50; attempt++) {
        const probe = await connect({ dataDir, startIfMissing: false }).catch((error: unknown) => error)
        const code = (probe as { code?: string }).code
        if (code === undefined || code === "not_running") break
        await Bun.sleep(100)
      }
      await setLimits(96)
      await runJob(dataDir)
      const afterRestart = await watch.within(8_000)
      expect(afterRestart.filter((update) => update.type === "notice" && update.level === "5")).toEqual([])
      expect(afterRestart.some((update) => update.type === "changed")).toBe(true)
    } finally {
      controller.abort()
      await finishStartedBackend(dataDir).catch(() => undefined)
      await removeDataDir(dataDir)
    }
  }, 120_000)
})
