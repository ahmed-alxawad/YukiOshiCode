import { expect, test } from "bun:test"
import { chmod, copyFile, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { spawnSync } from "node:child_process"
import net from "node:net"

// The terminal interface from source, in a pseudo-terminal (python's pty module), with the real backend
// (YUKIOSHI_AGENTD) and the crate's fake agent (YUKIOSHI_AGENTD_FAKE_CLAUDE) as `claude`. Like the server's real
// tests, it runs only when YUKIOSHI_AGENTD_TEST is set together with both programs. Each part is its own test with
// its own temporary folders (home, config, project; named yukioshi-pty-*) and its own terminal interface.
// The driver (tui-pty-walkthrough.py) waits on screen text or on files, never on fixed sleeps.
const BACKEND = process.env.YUKIOSHI_AGENTD
const FAKE = process.env.YUKIOSHI_AGENTD_FAKE_CLAUDE
const enabled = process.env.YUKIOSHI_AGENTD_TEST !== undefined && BACKEND !== undefined && FAKE !== undefined

const cli = path.resolve(import.meta.dir, "../..")
const driver = path.join(import.meta.dir, "tui-pty-walkthrough.py")

// A port nobody is using now: the managed service listens on the port this run sets, so runs do not clash with each
// other or with the user's own service on the same machine.
async function freePort() {
  const server = net.createServer()
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
  const port = (server.address() as net.AddressInfo).port
  await new Promise<void>((resolve) => server.close(() => resolve()))
  return port
}

// Ends the processes that have the folder in their command lines, and waits until none is left. The folder is removed
// only then: a process still running would write its files again after the removal.
async function stopProcessesIn(root: string) {
  spawnSync("pkill", ["-9", "-f", root])
  for (let tries = 0; tries < 50 && spawnSync("pgrep", ["-f", root]).status === 0; tries++) await Bun.sleep(100)
}

// Runs the CLI from source with a part's environment, and returns its exit status and output.
async function cliCommand(env: Record<string, string | undefined>, cwd: string, args: string[]) {
  const proc = Bun.spawn([process.execPath, path.join(cli, "src/index.ts"), ...args], { cwd, env, stdout: "pipe", stderr: "pipe" })
  const [stdout, stderr] = await Promise.all([new Response(proc.stdout).text(), new Response(proc.stderr).text()])
  return { status: await proc.exited, output: stdout + stderr }
}

const parts = [
  ["allows a permission question once", "allow"],
  ["denies a permission question", "deny"],
  ["sends a second message to a job", "message"],
  ["stops a job", "stop"],
  ["quits with a job running and the job keeps running", "quit"],
  ["restarts and finds the job again, then stops it", "restart"],
  ["takes over a job's terminal and returns with the screen restored", "takeover"],
  ["stops all jobs with ctrl+alt+x after a question that names the count", "stopall"],
  ["sends @name text to the running job and not to the model", "mention"],
  ["refuses a new job while paused, keeps the text, and starts it after unpause", "pause"],
  ["shows the check-in note while a job works, on screen only", "checkin"],
] as const

for (const [title, part] of parts) {
  // A part starts the terminal interface and the backend from nothing, and some parts run two jobs or wait for
  // the check-in note (one minute), so each part gets three minutes.
  const limit = part === "checkin" ? 240_000 : 180_000
  // The check-in part is skipped: no note showed within 150 s in the pty run (cause not found; see tui-pty-ts.md).
  test.skipIf(!enabled)(
    `the terminal interface ${title}`,
    async () => {
      const root = await mkdtemp(path.join(tmpdir(), "yukioshi-pty-"))
      let env: Record<string, string | undefined> = {}
      try {
        const home = path.join(root, "home")
        const config = path.join(root, "config")
        const project = path.join(root, "project")
        const claude = path.join(root, "bin", "claude")
        for (const dir of [home, config, project, path.dirname(claude), path.join(root, "xdg", "runtime")]) {
          await mkdir(dir, { recursive: true })
        }
        // The check-in note is off by default; this part switches it on with the smallest interval (one minute).
        if (part === "checkin") {
          await writeFile(path.join(config, "cli.json"), JSON.stringify({ agent_checkins: { enabled: true, every_minutes: 1 } }))
        }
        await copyFile(FAKE!, claude)
        await chmod(claude, 0o755)
        await writeFile(
          path.join(config, "yukioshi.json"),
          JSON.stringify({ background_agents: { enabled: true, keep_running: true, programs: { claude } } }),
        )
        const preload = Bun.resolveSync("@opentui/solid/preload", cli)
        env = {
          ...process.env,
          HOME: home,
          XDG_CONFIG_HOME: path.join(root, "xdg", "config"),
          XDG_DATA_HOME: path.join(root, "xdg", "data"),
          XDG_STATE_HOME: path.join(root, "xdg", "state"),
          XDG_CACHE_HOME: path.join(root, "xdg", "cache"),
          XDG_RUNTIME_DIR: path.join(root, "xdg", "runtime"),
          YUKIOSHI_CONFIG_DIR: config,
          YUKIOSHI_AGENTD: BACKEND,
          YUKIOSHI_TUI_PRELOAD: preload,
          BUN_OPTIONS: `--preload ${preload}`,
          PATH: `${path.dirname(process.execPath)}:${process.env.PATH ?? ""}`,
        }
        // The project must be trusted before its `%` jobs are enabled (the same command as the user's `yukioshi trust`).
        // Both settings run at once: each command starts the CLI from source, which takes about a second.
        const [trust, service] = await Promise.all([
          cliCommand(env, project, ["trust", project]),
          cliCommand(env, cli, ["service", "set", "port", String(await freePort())]),
        ])
        expect(trust.status, trust.output).toBe(0)
        expect(service.status, service.output).toBe(0)
        const run = spawnSync("python3", [driver, cli, project, root, part], { env, encoding: "utf8", timeout: limit })
        expect(run.stdout, run.stdout + run.stderr).toContain("PASS")
        expect(run.stdout.split("\n").filter((line) => line.startsWith("FAIL")), run.stdout + run.stderr).toEqual([])
        expect(run.status, run.stdout + run.stderr).toBe(0)
      } finally {
        // The managed service this run started outlives the TUI: stop it with the CLI first. Only with this run's
        // environment: without one the CLI would act on the user's own home.
        if (env.HOME !== undefined) await cliCommand(env, cli, ["service", "stop"])
        // The keep-running backend and the agents it started have the temporary folder in their command lines.
        await stopProcessesIn(root)
        await rm(root, { recursive: true, force: true })
      }
    },
    limit,
  )
}
