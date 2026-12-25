import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { confineWith, select } from "../../src/backend"
import { shellProfile } from "../../src/policy"

// One per process, as in the program: it keeps the holds of the session.
const backend = select("win32")

/** Runs one script in the sandbox, with `project` and a temporary folder below `root` writable. */
export async function sandboxed(project: string, root: string, shell: string, script: string) {
  const profile = shellProfile({
    platform: "win32",
    project: [project],
    writable: [],
    protected: [],
    temporary: path.join(root, "temporary"),
    home: os.homedir(),
    network: "allow",
  })
  const launch = await Effect.runPromise(
    Effect.scoped(
      confineWith(backend, profile, { command: script, args: [], shell, cwd: project, environment: process.env }),
    ),
  )
  return Bun.spawnSync([launch.command, ...launch.args], { cwd: project, env: launch.environment, timeout: 120_000 })
}
