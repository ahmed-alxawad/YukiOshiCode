import { programFile } from "@yukioshi/util/path-program"
import fs from "node:fs"
import path from "node:path"
import { spawn } from "node:child_process"
import type { Verification } from "@yukioshi/schema/verification"
import {
  VerificationEngine,
  planVerification,
  summarizeVerification,
  noChangesVerification,
  type FileChangeInput,
  type ProjectCommandInput,
  type PlannedCheck,
  type ToolExecutionResult,
} from "./index.js"
import { childEnvironment } from "@yukioshi/util/child-env"
import { internalGitArgs, internalGitEnvironment, internalGitTimeout } from "../git-internal.js"
import { Global } from "@yukioshi/util/global"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"
import { ProjectTrust } from "../project/trust.js"

function splitCommandLine(value: string, variable: string): string[] {
  const result: string[] = []
  let current = ""
  let quote: "'" | '"' | undefined
  let started = false

  for (let index = 0; index < value.length; index++) {
    const char = value[index]

    if (quote) {
      if (char === quote) {
        quote = undefined
        started = true
        continue
      }
      if (char === "\\" && quote === '"' && ['"', "\\"].includes(value[index + 1] ?? "")) {
        current += value[++index]
        started = true
        continue
      }
      current += char
      started = true
      continue
    }

    if (char === "'" || char === '"') {
      quote = char
      started = true
      continue
    }
    if (/\s/.test(char)) {
      if (started) {
        result.push(current)
        current = ""
        started = false
      }
      continue
    }
    if (char === "\\" && /[\s'"\\]/.test(value[index + 1] ?? "")) {
      current += value[++index]
      started = true
      continue
    }
    current += char
    started = true
  }

  if (quote) throw new Error(`${variable} contains an unterminated ${quote} quote`)
  if (started) result.push(current)
  if (!result[0]) throw new Error(`${variable} must contain an executable command`)
  return result
}

function commandOverride(kind: ProjectCommandInput["kind"], variable: string): ProjectCommandInput | undefined {
  const value = process.env[variable]?.trim()
  if (!value) return undefined
  const [command, ...args] = splitCommandLine(value, variable)
  return { kind, label: value, command, args }
}

/**
 * Minimal client contract needed for post-turn diff and message detection. It matches the 2.6.7 client:
 * `session.diff` answers the file list itself, `message.list` answers `{ data, cursor }`.
 */
export interface VerificationClient {
  readonly session?: {
    diff?(input: { sessionID: string; from?: string; to?: string; context?: number }): Promise<any>
  }
  readonly message?: {
    list?(input: { sessionID: string; limit?: number; order?: "asc" | "desc" }): Promise<any>
  }
}

/** The list an SDK answer carries, whether it is the array itself or `{ data: [...] }`. */
function listOf(value: any): any[] | undefined {
  if (Array.isArray(value)) return value
  if (Array.isArray(value?.data)) return value.data
  return undefined
}

/** Adds the file paths named by completed edit, write and patch tool parts and patch parts. */
function inspectParts(parts: any[], diffFiles: string[]) {
  for (const part of parts) {
    if (part.type === "patch" && Array.isArray(part.files)) {
      diffFiles.push(...part.files)
    }
    if (part.type === "tool" && part.state?.status === "completed") {
      const input = part.state?.input
      const pathVal = input?.filePath ?? input?.path ?? input?.file
      if (typeof pathVal === "string" && ["edit", "write", "apply_patch"].includes(part.tool)) {
        diffFiles.push(pathVal)
      }
    }
  }
}

/** Discovers how to test, lint, and type-check the project based on package/project metadata. */
export async function discoverProjectCommands(cwd: string, trusted: boolean): Promise<ProjectCommandInput[]> {
  // Automatic verification runs project code: its scripts, its own binaries, and the toolchains that build and test it
  // (cargo, go, python, make). Until the user trusts the project, none of them starts.
  if (!trusted) return []

  // If a single full verify command override is provided, use it directly
  const verify = commandOverride("test", "YUKIOSHI_VERIFY_COMMAND")
  if (verify) return [verify]

  const commands: ProjectCommandInput[] = []

  // Check explicit environment overrides first
  const test = commandOverride("test", "YUKIOSHI_VERIFY_TEST_CMD")
  if (test) commands.push(test)
  const typecheck = commandOverride("typecheck", "YUKIOSHI_VERIFY_TYPECHECK_CMD")
  if (typecheck) commands.push(typecheck)
  const lint = commandOverride("lint", "YUKIOSHI_VERIFY_LINT_CMD")
  if (lint) commands.push(lint)

  // 1. Node / TypeScript / JavaScript ecosystem
  const pkgPath = path.join(cwd, "package.json")
  if (fs.existsSync(pkgPath)) {
    try {
      const content = fs.readFileSync(pkgPath, "utf8")
      const pkg = JSON.parse(content)
      const scripts = (pkg.scripts && typeof pkg.scripts === "object" ? pkg.scripts : {}) as Record<string, string>

      let pm = "npm"
      if (typeof pkg.packageManager === "string") {
        const name = pkg.packageManager.split("@")[0]
        if (["bun", "pnpm", "yarn", "npm"].includes(name)) pm = name
      } else if (fs.existsSync(path.join(cwd, "bun.lockb")) || fs.existsSync(path.join(cwd, "bun.lock"))) {
        pm = "bun"
      } else if (fs.existsSync(path.join(cwd, "pnpm-lock.yaml"))) {
        pm = "pnpm"
      } else if (fs.existsSync(path.join(cwd, "yarn.lock"))) {
        pm = "yarn"
      }

      const scriptNames = Object.keys(scripts)
      const SCRIPT_KINDS: readonly [string, RegExp][] = [
        ["typecheck", /^(typecheck|type-check|check-types|types|tsc|check:types)$/],
        ["lint", /^(lint|lint:check|eslint)$/],
        ["test", /^(test|tests|test:unit|unit)$/],
      ]

      for (const [kind, regex] of SCRIPT_KINDS) {
        if (commands.some((c) => c.kind === kind)) continue
        const matched = scriptNames.find((name) => regex.test(name))
        if (matched) {
          const isTestCmd = kind === "test" && matched === "test"
          const args = isTestCmd && pm === "npm" ? ["test"] : ["run", matched]
          commands.push({
            kind,
            label: `${pm} ${args.join(" ")}`,
            command: pm,
            args,
          })
        }
      }

      // TypeScript fallback for typecheck if tsconfig exists
      if (!commands.some((c) => c.kind === "typecheck")) {
        const deps = { ...(pkg.dependencies || {}), ...(pkg.devDependencies || {}) }
        if ("typescript" in deps && fs.existsSync(path.join(cwd, "tsconfig.json"))) {
          const tscBin = path.join(cwd, "node_modules", ".bin", process.platform === "win32" ? "tsc.cmd" : "tsc")
          if (fs.existsSync(tscBin)) {
            commands.push({
              kind: "typecheck",
              label: "tsc --noEmit",
              command: tscBin,
              args: ["--noEmit"],
            })
          }
        }
      }
    } catch {}
  }

  // 2. Python ecosystem
  const pyproject = path.join(cwd, "pyproject.toml")
  const hasPython =
    fs.existsSync(pyproject) || fs.existsSync(path.join(cwd, "pytest.ini")) || fs.existsSync(path.join(cwd, "setup.py"))
  if (hasPython) {
    const pythonBin = process.platform === "win32" ? "python" : "python3"
    if (!commands.some((c) => c.kind === "test")) {
      commands.push({
        kind: "test",
        label: "pytest",
        command: pythonBin,
        args: ["-m", "pytest", "-q"],
      })
    }
  }

  // 3. Rust ecosystem
  if (fs.existsSync(path.join(cwd, "Cargo.toml"))) {
    if (!commands.some((c) => c.kind === "typecheck")) {
      commands.push({ kind: "typecheck", label: "cargo check", command: "cargo", args: ["check", "--quiet"] })
    }
    if (!commands.some((c) => c.kind === "test")) {
      commands.push({ kind: "test", label: "cargo test", command: "cargo", args: ["test", "--quiet"] })
    }
  }

  // 4. Go ecosystem
  if (fs.existsSync(path.join(cwd, "go.mod"))) {
    if (!commands.some((c) => c.kind === "test")) {
      commands.push({ kind: "test", label: "go test", command: "go", args: ["test", "./..."] })
    }
  }

  return commands
}

/** Detects changed files for the turn by checking the session diff, then the prompt result, then git status. */
export async function detectTurnChangedFiles(
  client: VerificationClient,
  sessionID: string,
  promptResult?: any,
  cwd = process.cwd(),
): Promise<FileChangeInput[]> {
  const diffFiles: string[] = []

  // The turn's user message: named by the prompt result, otherwise the newest user message of the session.
  const promptInfo = promptResult?.data?.info ?? promptResult?.info ?? promptResult
  let userMsgID = typeof promptInfo?.parentID === "string" ? promptInfo.parentID : undefined
  if (!userMsgID && client.message?.list) {
    try {
      const latest = listOf(await client.message.list({ sessionID, limit: 20, order: "desc" }))?.find(
        (message) => message?.type === "user" && typeof message.id === "string",
      )
      userMsgID = latest?.id
    } catch {}
  }

  // A turn whose diff query answers is scoped: an empty answer means the turn changed nothing, so no fallback.
  let scoped = false
  if (userMsgID && client.session?.diff) {
    try {
      const diffs = listOf(await client.session.diff({ sessionID, from: userMsgID, to: userMsgID, context: 0 }))
      if (diffs) {
        scoped = true
        for (const item of diffs) if (item?.file) diffFiles.push(item.file)
      }
    } catch {}
  }

  if (promptResult?.data?.parts && Array.isArray(promptResult.data.parts)) {
    inspectParts(promptResult.data.parts, diffFiles)
  } else if (promptResult?.parts && Array.isArray(promptResult.parts)) {
    inspectParts(promptResult.parts, diffFiles)
  }

  // 4. A whole-worktree fallback is useful only when there is no completed
  // turn to scope against. A concrete no-edit turn must remain a no-edit turn.
  if (!scoped && diffFiles.length === 0 && promptResult == null) {
    try {
      const { execFileSync } = await import("node:child_process")
      const statusOut = execFileSync(programFile("git"), internalGitArgs(["status", "--porcelain"]), {
        cwd,
        encoding: "utf8",
        env: internalGitEnvironment(),
        timeout: internalGitTimeout(),
        stdio: ["ignore", "pipe", "ignore"],
      })
      for (const line of statusOut.split(/\r?\n/)) {
        const trimmed = line.trim()
        if (!trimmed) continue
        const file = trimmed.slice(2).trim()
        if (file) diffFiles.push(file)
      }
    } catch {}
  }

  // Normalize paths to be relative to cwd
  const normalized = diffFiles
    .filter(Boolean)
    .map((p) => (path.isAbsolute(p) ? path.relative(cwd, p) : p))
    .filter((p) => !p.startsWith("..") && !path.isAbsolute(p))

  const unique = Array.from(new Set(normalized))
  return unique.map((p) => ({ path: p, kind: "modified" }))
}

/** Executes an external command as a verification tool check. */
export async function executeVerificationCommand(
  cmd: ProjectCommandInput,
  cwd: string,
  timeoutMs = 60_000,
): Promise<ToolExecutionResult> {
  const started = Date.now()
  return new Promise<ToolExecutionResult>((resolve) => {
    let stdout = ""
    let stderr = ""
    let settled = false
    let timedOut = false
    let forceKillTimer: ReturnType<typeof setTimeout> | undefined
    let timeoutResolutionTimer: ReturnType<typeof setTimeout> | undefined

    const proc = spawn(cmd.command ?? "", cmd.args ? [...cmd.args] : [], {
      cwd,
      env: childEnvironment(),
      stdio: ["ignore", "pipe", "pipe"],
      shell: false,
      // A separate POSIX process group lets timeout cleanup reach test-runner
      // workers as well as the package-manager process we launched directly.
      detached: process.platform !== "win32",
    })

    const signalTree = (signal: "SIGTERM" | "SIGKILL") => {
      if (!proc.pid) return
      if (process.platform === "win32") {
        if (signal !== "SIGKILL") return
        const killer = spawn(windowsSystemProgram("taskkill.exe"), ["/pid", String(proc.pid), "/T", "/F"], {
          env: childEnvironment(),
          stdio: "ignore",
          windowsHide: true,
        })
        killer.on("error", () => {})
        return
      }
      try {
        process.kill(-proc.pid, signal)
      } catch {
        try {
          proc.kill(signal)
        } catch {}
      }
    }

    const resolveTimeout = () => {
      if (settled) return
      settled = true
      resolve({
        status: "failed",
        output: `Command timed out after ${timeoutMs}ms`,
        exitCode: 124,
        durationMs: Date.now() - started,
      })
    }

    const timer = setTimeout(() => {
      if (settled) return
      timedOut = true
      signalTree("SIGTERM")
      forceKillTimer = setTimeout(() => signalTree("SIGKILL"), process.platform === "win32" ? 0 : 250)
      // Do not report completion before the forced tree-kill phase. A direct
      // child can close while a detached worker continues running.
      timeoutResolutionTimer = setTimeout(resolveTimeout, process.platform === "win32" ? 500 : 350)
    }, timeoutMs)

    proc.stdout?.on("data", (chunk: Buffer) => {
      if (stdout.length < 50_000) stdout += chunk.toString()
    })
    proc.stderr?.on("data", (chunk: Buffer) => {
      if (stderr.length < 50_000) stderr += chunk.toString()
    })

    proc.on("error", (err) => {
      if (settled || timedOut) return
      settled = true
      clearTimeout(timer)
      if (forceKillTimer) clearTimeout(forceKillTimer)
      if (timeoutResolutionTimer) clearTimeout(timeoutResolutionTimer)
      resolve({
        status: "failed",
        output: err.message,
        exitCode: 1,
        durationMs: Date.now() - started,
      })
    })

    proc.on("close", (code) => {
      if (settled || timedOut) return
      settled = true
      clearTimeout(timer)
      if (forceKillTimer) clearTimeout(forceKillTimer)
      if (timeoutResolutionTimer) clearTimeout(timeoutResolutionTimer)
      const output = (stdout + "\n" + stderr).trim()
      resolve({
        status: code === 0 ? "success" : "failed",
        output,
        exitCode: code ?? (code === null ? 1 : 0),
        durationMs: Date.now() - started,
      })
    })
  })
}

export interface RunVerificationOptions {
  readonly cwd: string
  readonly client: VerificationClient
  readonly sessionID: string
  readonly promptResult?: any
  readonly skip?: boolean
  readonly commandsOverride?: readonly ProjectCommandInput[]
  readonly changedFilesOverride?: readonly FileChangeInput[]
  readonly onStart?: (planned: readonly PlannedCheck[]) => void
  readonly onCheck?: (check: Verification.Check) => void
}

/**
 * Executes the core verification pipeline:
 * 1. Checks skip flag
 * 2. Detects changed files
 * 3. Discovers project commands
 * 4. Plans checks
 * 5. Runs the verification engine
 * 6. Returns the derived Verification.Summary
 */
export async function runVerificationPipeline(options: RunVerificationOptions): Promise<Verification.Summary> {
  if (options.skip || process.env.YUKIOSHI_SKIP_VERIFY === "1" || process.env.YUKIOSHI_SKIP_VERIFY === "true") {
    return {
      status: "SKIPPED_BY_USER",
      checks: [],
      explanation: "Verification was skipped at your request.",
    }
  }

  // Detect changed files
  const changedFiles =
    options.changedFilesOverride ??
    (await detectTurnChangedFiles(options.client, options.sessionID, options.promptResult, options.cwd))

  if (changedFiles.length === 0) {
    return noChangesVerification()
  }

  // Discover project commands
  const trusted = await ProjectTrust.trustedProject(options.cwd, Global.Path.state).catch((error: unknown) => {
    if (error instanceof ProjectTrust.ProjectFilesUnchecked) return error
    throw error
  })
  if (trusted instanceof Error) return { status: "UNAVAILABLE", checks: [], explanation: trusted.message }
  // An explicit command list is the caller's own choice; automatic discovery waits for trust.
  if (!trusted && options.commandsOverride === undefined) {
    return {
      status: "UNAVAILABLE",
      checks: [],
      explanation:
        "The project is not trusted, so none of its checks ran. To let them run, trust the project once with `yukioshi trust` in its folder.",
    }
  }
  const commands = options.commandsOverride ?? (await discoverProjectCommands(options.cwd, trusted))

  // Plan verification
  const planned = planVerification(changedFiles, commands, false)
  if (planned.length === 0) {
    return summarizeVerification([])
  }

  options.onStart?.(planned)

  const engine = new VerificationEngine({
    commands,
    readFile: async (relativePath: string) => {
      try {
        return await fs.promises.readFile(path.resolve(options.cwd, relativePath), "utf8")
      } catch {
        return undefined
      }
    },
    runTool: async (name: string) => {
      let kind = ""
      if (name === "run_typecheck") kind = "typecheck"
      else if (name === "run_lint") kind = "lint"
      else if (name === "run_tests") kind = "test"

      const targetCmd = commands.find((c) => c.kind === kind)
      if (!targetCmd || !targetCmd.command) {
        return {
          status: "failed",
          output: `No command configured for ${name}`,
          durationMs: 0,
        }
      }
      return executeVerificationCommand(targetCmd, options.cwd)
    },
    onCheck: options.onCheck,
  })

  return engine.verify(changedFiles)
}
