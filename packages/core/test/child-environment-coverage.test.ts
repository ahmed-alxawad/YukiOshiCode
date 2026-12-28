import { describe, expect, test } from "bun:test"
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs"
import path from "node:path"

// Every source file that starts a program must build the program's environment with the shared helpers, or be listed
// here with the reason it may do otherwise. A new spawn in another file fails this test until it is reviewed.
const PACKAGES = path.resolve(import.meta.dir, "../..")
const SPAWN = /(?<![\w.])(?:spawn|spawnSync|execFile|execFileSync|execSync)\(|ChildProcess\.make\(|Bun\.spawn\(/
const HELPER = /\b(?:childEnvironment|internalGitEnvironment|spawnEnvironment)\(/

const SANDBOX = "the sandbox launcher builds this environment from the sandbox profile"
const SHELL = "the shell tool: its environment drops YukiOshi's sign-ins through visibleEnv in shell.ts"

const ALLOWED: Record<string, string> = {
  "client/src/service-contender.ts": "starts the local server, which receives its own lease password on purpose",
  "client/src/process-start.ts": "asks ps or tasklist about one process; the environment is three fixed variables, none of the host's secrets",
  "cli/src/services/standalone.ts": "starts the local server, which receives its own lease password on purpose",
  "core/src/delegate/client.ts": "delegate env comes from sanitizeDelegateEnv, which drops every YUKIOSHI_ variable",
  "core/src/mcp/client.ts": "the stdio transport it calls takes its environment from McpEnvironment.spawnEnvironment",
  "core/src/pty/pty.bun.ts": "terminal backend; the environment is built by pty.ts with childEnvironment",
  "core/src/pty/pty.workerd.ts": "terminal backend stub; the environment is built by pty.ts with childEnvironment",
  "core/src/shell-backend.ts": "docker kill; the environment is filtered by isInherited in this file",
  "core/src/shell.ts": SHELL,
  "core/src/environment/exec-defaults.ts": "runs commands of the local environment; the sandbox profile wraps them",
  "core/src/worktree.ts": "starts the worktree shell; its environment is set at this call, not by childEnvironment",
  "sandbox/src/backend.ts": SANDBOX,
  "sandbox/src/bubblewrap.ts": SANDBOX,
  "sandbox/src/mutation.ts": SANDBOX,
  "sandbox/src/opencode-sandbox-network-relay.ts": SANDBOX,
  "sandbox/src/windows.ts": SANDBOX,
  "cli/src/commands/handlers/pr.ts": "starts this CLI again for the agent run, which keeps its own environment on purpose",
  "cli/src/commands/handlers/watch.ts": "starts this CLI again for the agent run, which keeps its own environment on purpose",
  "util/src/cross-spawn-spawner.ts": "spawner plumbing: the command it runs already carries its environment",
  "util/src/process.ts": "spawner plumbing: the command passed in already carries its environment",
}

function walk(directory: string): string[] {
  return readdirSync(directory).flatMap((name) => {
    const full = path.join(directory, name)
    if (statSync(full).isDirectory()) return name === "node_modules" ? [] : walk(full)
    return /\.(ts|tsx|mjs)$/.test(name) && !/\.test\.|\.d\.ts$/.test(name) ? [full] : []
  })
}

/** Source files of every package, keyed like "core/src/shell.ts". */
function sourceFiles(): Map<string, string> {
  const files = new Map<string, string>()
  for (const pkg of readdirSync(PACKAGES)) {
    const src = path.join(PACKAGES, pkg, "src")
    if (!existsSync(src)) continue
    for (const file of walk(src)) files.set(path.relative(PACKAGES, file).split(path.sep).join("/"), readFileSync(file, "utf8"))
  }
  return files
}

describe("child programs get their environment from the shared helpers", () => {
  const spawning = [...sourceFiles()].filter(([, text]) => SPAWN.test(text))

  test("every file that starts a program uses a helper or is listed with a reason", () => {
    const unreviewed = spawning.filter(([key, text]) => !HELPER.test(text) && ALLOWED[key] === undefined).map(([key]) => key)
    expect(unreviewed).toEqual([])
  })

  // A helper elsewhere in the file is not enough: each call must pass its environment, close to the call itself.
  test("every call that starts a program passes its environment, unless its file is listed", () => {
    const bare = spawning
      .filter(([key]) => ALLOWED[key] === undefined)
      .flatMap(([key, text]) =>
        [...text.matchAll(new RegExp(SPAWN.source, "g"))].flatMap((match) => {
          const start = match.index ?? 0
          const window = text.slice(start, start + 600)
          return HELPER.test(window) || /\benv\s*[:,}]/.test(window) ? [] : [`${key}:${text.slice(0, start).split("\n").length}`]
        }),
      )
    expect(bare).toEqual([])
  })

  test("every listed file still starts a program, so the list does not go stale", () => {
    const spawnKeys = new Set(spawning.map(([key]) => key))
    const stale = Object.keys(ALLOWED).filter((key) => !spawnKeys.has(key))
    expect(stale).toEqual([])
  })
})
