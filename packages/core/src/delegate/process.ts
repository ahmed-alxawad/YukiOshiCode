import { spawn, type ChildProcess } from "node:child_process"
import { Redact } from "../redact"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"

// Stops a delegated agent and its children, and keeps credentials out of the child environment.

export interface KillDeps {
  platform?: NodeJS.Platform
  spawnFn?: typeof spawn
  /** The Windows folder; read from the kernel when omitted. Tests set it so they run off Windows. */
  windowsDirectory?: string
}

/**
 * Kill a process and its entire process tree cleanly. `child.killed` only says a signal was sent to the
 * leader, not that its descendants are gone, so it is not a reason to skip the tree kill.
 */
export async function killProcessTree(child: ChildProcess, deps: KillDeps = {}): Promise<void> {
  const pid = child.pid
  if (!pid) return

  if ((deps.platform ?? process.platform) === "win32") {
    // Asynchronous: a synchronous taskkill would freeze the whole event loop while it runs.
    await new Promise<void>((resolve) => {
      try {
        const program = windowsSystemProgram("taskkill.exe", { platform: "win32", directory: deps.windowsDirectory })
        const killer = (deps.spawnFn ?? spawn)(program, ["/pid", String(pid), "/T", "/F"], {
          stdio: "ignore",
          windowsHide: true,
        })
        const timer = setTimeout(resolve, 5_000)
        const done = () => {
          clearTimeout(timer)
          resolve()
        }
        killer.once("error", done)
        killer.once("close", done)
      } catch {
        resolve()
      }
    })
    return
  }

  // POSIX: Kill process group
  try {
    process.kill(-pid, "SIGTERM")
  } catch (err: any) {
    if (err.code !== "ESRCH") {
      try {
        process.kill(pid, "SIGTERM")
      } catch {}
    }
  }

  // Allow brief grace period for cleanup, then SIGKILL if still alive
  await new Promise((resolve) => setTimeout(resolve, 300))

  try {
    process.kill(-pid, "SIGKILL")
  } catch (err: any) {
    if (err.code !== "ESRCH") {
      try {
        process.kill(pid, "SIGKILL")
      } catch {}
    }
  }
}


const SECRET_NAME =
  /(?:^|_)(?:TOKEN|SECRET|PASSWORD|PASSWD|PASSPHRASE|CREDENTIALS?|PRIVATE_KEY|API_?KEY|ACCESS_?KEY|SESSION_?KEY|AUTH)$|^(?:AWS|AZURE|GCP|GOOGLE_APPLICATION)_|^NPM_CONFIG_.*AUTH|^(?:DOCKER|REGISTRY)_.*(?:PASS|TOKEN)/

export function sanitizeDelegateEnv(baseEnv: NodeJS.ProcessEnv): Record<string, string> {
  const result: Record<string, string> = {}
  for (const [key, value] of Object.entries(baseEnv)) {
    if (value === undefined) continue
    const upper = key.toUpperCase()
    if (
      upper.endsWith("_API_KEY") ||
      upper.endsWith("_API_TOKEN") ||
      upper.endsWith("_SECRET_KEY") ||
      upper.endsWith("_ACCESS_TOKEN")
    ) {
      continue
    }
    if (upper === "GITHUB_TOKEN" || upper === "GH_TOKEN" || upper === "GIT_TOKEN") continue
    // Anything that looks like a credential, whoever it belongs to, and the ssh agent socket. A delegated
    // agent signs in with its own login; if it needs another variable, the agent's `env` setting passes it.
    if (SECRET_NAME.test(upper) || upper === "SSH_AUTH_SOCK" || upper === "DATABASE_URL") continue
    if (upper.startsWith("YUKIOSHI_")) continue
    // Whatever the variable is called, a value that is itself a credential (a token, a key, a URL with a
    // password) is not handed to the delegated agent.
    if (Redact.mask(value) !== value) continue
    if (
      upper.startsWith("ANTHROPIC_") ||
      upper.startsWith("OPENAI_") ||
      upper.startsWith("GEMINI_") ||
      upper.startsWith("GOOGLE_API") ||
      upper.startsWith("DEEPSEEK_") ||
      upper.startsWith("MISTRAL_") ||
      upper.startsWith("GROQ_") ||
      upper.startsWith("COHERE_") ||
      upper.startsWith("TOGETHER_") ||
      upper.startsWith("OPENROUTER_") ||
      upper.startsWith("AWS_SECRET")
    ) {
      continue
    }
    result[key] = value
  }
  return result
}

