#!/usr/bin/env bun
// Backend smoke of a built binary: `bun script/backend-smoke.ts <path-to-yukioshi> [expected-version]`.
//
// Runs in a throwaway home with no agent programs and no sign-ins: the program unpacks the agent backend, the
// background server starts it, a job list is answered, and the server is stopped again. On Windows the sandbox
// launcher must sit beside the unpacked backend. Uses only Bun's built-ins and makes no outside request.
import { mkdtemp, mkdir, readdir, realpath, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"

const argument = process.argv[2]
if (!argument) throw new Error("usage: bun script/backend-smoke.ts <path-to-yukioshi> [expected-version]")
const binary = path.resolve(argument)
const expected = process.argv[3]
const windows = process.platform === "win32"

// The backend's Unix socket lies deep in this folder and its path is limited to 100 bytes. The macOS temporary
// folder is too long for that, so the test home is made under /tmp there.
// /tmp is a link to /private/tmp there, so the real path is used.
const root =
  process.platform === "darwin"
    ? await realpath(await mkdtemp("/tmp/ys-smoke-"))
    : await mkdtemp(path.join(os.tmpdir(), "yukioshi-backend-smoke-"))
const project = path.join(root, "project")
const env = {
  ...process.env,
  HOME: root,
  USERPROFILE: root,
  YUKIOSHI_TEST_HOME: root,
  XDG_CACHE_HOME: path.join(root, "cache"),
  XDG_CONFIG_HOME: path.join(root, "config"),
  XDG_DATA_HOME: path.join(root, "data"),
  XDG_STATE_HOME: path.join(root, "state"),
  YUKIOSHI_DISABLE_MODELS_FETCH: "1",
}
// The environment must not point at a backend outside the test home.
delete (env as Record<string, string | undefined>).YUKIOSHI_AGENTD

async function run(args: string[]) {
  const child = Bun.spawn([binary, ...args], { cwd: project, env, stdin: "ignore", stdout: "pipe", stderr: "pipe", timeout: 120_000 })
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  if (code !== 0) throw new Error(`yukioshi ${args.join(" ")} exited with ${code}\n${stdout}\n${stderr}`)
  console.log(`ok: yukioshi ${args.join(" ")}`)
  return stdout
}

async function files(dir: string): Promise<string[]> {
  const found: string[] = []
  for (const entry of await readdir(dir, { withFileTypes: true }).catch(() => [])) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) found.push(...(await files(full)))
    else found.push(full)
  }
  return found
}

// The backend outlives `service stop` until it has been idle for ten minutes. Windows cannot delete a program
// that runs, so the one started from this test home is ended first. Its folder name is random, so nothing else matches.
async function stopBackend() {
  const name = path.basename(root)
  const command = windows
    ? [
        "powershell",
        "-NoProfile",
        "-Command",
        `$found = Get-Process yukioshi-agentd* -ErrorAction SilentlyContinue | Where-Object { $_.Path -like '*${name}*' }; if ($found) { $found | Stop-Process -Force; $found | Wait-Process -Timeout 30 }`,
      ]
    : ["pkill", "-f", name]
  await Bun.spawn(command, { stdin: "ignore", stdout: "ignore", stderr: "inherit", timeout: 60_000 }).exited
}

try {
  await mkdir(project, { recursive: true })
  const version = (await run(["--version"])).trim()
  if (expected !== undefined && version !== expected) throw new Error(`version is '${version}', expected '${expected}'`)

  // Unpacks the backend into the private data folder and prints its path.
  const info = await run(["debug", "agentd"])
  const program = /^program: (.+)$/m.exec(info)?.[1]?.trim()
  if (!program) throw new Error(`the backend program is not reported:\n${info}`)
  if (!path.resolve(program).startsWith(root)) throw new Error(`the backend program is outside the test home: ${program}`)

  // Starts the background server, which starts the backend when a job is asked for.
  await run(["service", "start"])
  await run(["jobs", "list", "--json"])

  if (windows) {
    const unpacked = (await files(root)).filter((file) => path.basename(file).startsWith("yukioshi-agentd"))
    const launcher = unpacked.map((file) => path.join(path.dirname(file), "yukioshi-sandbox-windows.exe"))
    const present = await Promise.all(launcher.map((file) => Bun.file(file).exists()))
    if (unpacked.length === 0 || !present.some(Boolean)) {
      throw new Error("the sandbox launcher (yukioshi-sandbox-windows.exe) is not unpacked beside the backend")
    }
  }
  console.log(`ok: backend smoke passed (${version})`)
} finally {
  await run(["service", "stop"]).catch((error) => console.warn(error.message))
  await stopBackend().catch((error) => console.warn(error.message))
  // A leftover temporary folder does not make a good build a bad one.
  await rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch((error) => console.warn(error.message))
}
