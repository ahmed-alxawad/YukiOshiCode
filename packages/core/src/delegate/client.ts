import { spawn, type ChildProcess } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import {
  ClientSideConnection,
  ndJsonStream,
  type Client,
  type PermissionOption,
  type RequestPermissionOutcome,
  type RequestPermissionRequest,
  type RequestPermissionResponse,
  type SessionNotification,
  type StopReason,
  type ToolCallUpdate,
  type WriteTextFileRequest,
  type WriteTextFileResponse,
  type ReadTextFileRequest,
  type ReadTextFileResponse,
} from "@agentclientprotocol/sdk"
import { ChildRegistry } from "@yukioshi/util/child-registry"
import { DEFAULT_TIMEOUT, type Agent as ConfigAgent } from "@yukioshi/schema/config/delegate"
import { Redact } from "../redact.js"
import { killProcessTree, sanitizeDelegateEnv } from "./process.js"
import { mergeEnv, planSpawn } from "./spawn.js"

// A timer cannot hold more than about 24 days; a larger delay would fire at once.
const MAX_TIMER_MS = 2_147_483_647

export interface DelegateRunOptions {
  agentName: string
  agentConfig: ConfigAgent
  prompt: string
  cwd: string
  abortSignal: AbortSignal
  /** Version reported to the agent in the ACP handshake. */
  clientVersion: string
  /** Limit for each ACP handshake step in milliseconds; defaults to HANDSHAKE_TIMEOUT. For tests. */
  handshakeTimeoutMs?: number
  onProgress?: (title: string, metadata?: Record<string, unknown>) => void
  askPermission: (toolCall: ToolCallUpdate, options: PermissionOption[]) => Promise<RequestPermissionOutcome>
}

export interface DelegateRunResult {
  finalMessage: string
  filesChanged: string[]
  stopReason: StopReason
}

/**
 * Like assertInCwd, and also follows symbolic links: a link inside the project that points elsewhere (a
 * repository can contain one) must not let the delegated agent read or write outside the project.
 */
export function assertInCwd(targetPath: string, cwd: string): string {
  if (!targetPath) throw new Error("Path cannot be empty.")
  const resolved = path.isAbsolute(targetPath) ? path.resolve(targetPath) : path.resolve(cwd, targetPath)
  const rel = path.relative(cwd, resolved)
  if (rel === ".." || rel.startsWith(".." + path.sep) || path.isAbsolute(rel)) {
    throw new Error(`Path "${targetPath}" resolves outside project directory "${cwd}".`)
  }
  return resolved
}

export async function resolveInCwd(targetPath: string, cwd: string): Promise<string> {
  const resolved = assertInCwd(targetPath, cwd)
  const root = await fs.promises.realpath(cwd).catch(() => path.resolve(cwd))
  let existing = resolved
  for (;;) {
    const real = await fs.promises.realpath(existing).catch((error: NodeJS.ErrnoException) => {
      if (error.code === "ENOENT" || error.code === "ENOTDIR") return undefined
      throw error
    })
    if (real !== undefined) {
      const rel = path.relative(root, real)
      if (rel === ".." || rel.startsWith(".." + path.sep) || path.isAbsolute(rel))
        throw new Error(`Path "${targetPath}" resolves outside project directory "${cwd}" through a link.`)
      return resolved
    }
    const parent = path.dirname(existing)
    if (parent === existing) return resolved
    existing = parent
  }
}

// What the agent wrote on stderr ends up in an error the model reads: mask secrets and keep it short.
function shownStderr(text: string) {
  const masked = Redact.mask(text.trim())
  return masked.length > 1_000 ? `${masked.slice(0, 1_000)}…` : masked
}

const READ_MAX = 10 * 1024 * 1024
const STDERR_MAX = 64 * 1024

/** How long an agent may take to answer the ACP handshake (initialize and new session), each. */
export const HANDSHAKE_TIMEOUT = 60_000

/** Run a delegated task to an external coding agent over ACP. */
export async function runDelegate(options: DelegateRunOptions): Promise<DelegateRunResult> {
  const { agentName, agentConfig, prompt, cwd, abortSignal, onProgress, askPermission } = options

  if (!agentConfig.command || agentConfig.command.length === 0) {
    throw new Error(`Agent "${agentName}" has no command configured.`)
  }

  const [cmd, ...args] = agentConfig.command

  const platform = process.platform
  const env = mergeEnv(platform, sanitizeDelegateEnv(process.env), agentConfig.env ?? {})
  const plan = planSpawn(cmd, args, { platform, env, cwd, exists: (file) => fs.existsSync(file) })

  let child: ChildProcess
  try {
    child = spawn(plan.command, plan.args, {
      cwd,
      env,
      ...(plan.windowsVerbatimArguments ? { windowsVerbatimArguments: true } : {}),
      windowsHide: true,
      stdio: ["pipe", "pipe", "pipe"],
      detached: process.platform !== "win32",
    })
  } catch (err: any) {
    if (err.code === "ENOENT") {
      throw new Error(
        `Agent "${agentName}" failed to start: command "${cmd}" was not found (ENOENT). Ensure "${cmd}" is installed and available in PATH.`,
      )
    }
    throw new Error(`Agent "${agentName}" failed to spawn: ${err.message}`)
  }

  ChildRegistry.track(child, process.platform !== "win32")

  let stderrBuffer = ""
  child.stderr?.on("data", (chunk: Buffer) => {
    if (stderrBuffer.length < STDERR_MAX) stderrBuffer += chunk.toString()
  })

  // Watch for startup failure before connection establishes
  let earlyExitError: Error | null = null
  let exited = false

  const exitPromise = new Promise<never>((_, reject) => {
    child.on("error", (err: any) => {
      exited = true
      if (err.code === "ENOENT") {
        earlyExitError = new Error(
          `Agent "${agentName}" failed to start: command "${cmd}" was not found. Ensure "${cmd}" is installed and available in PATH.`,
        )
      } else {
        earlyExitError = new Error(`Agent "${agentName}" failed with error: ${err.message}`)
      }
      reject(earlyExitError)
    })

    const handleTermination = (code: number | null, signal: NodeJS.Signals | null) => {
      exited = true
      if (!earlyExitError) {
        const stderr = shownStderr(stderrBuffer)
        const isAuthError = /auth|login|unauthenticated|not logged in|api[ _-]?key|token/i.test(stderr)
        if (isAuthError) {
          earlyExitError = new Error(
            `Agent "${agentName}" is not logged in: ${stderr}. Please log in first using "${agentName} login" (or the appropriate login command) or provide required credentials in your configuration.`,
          )
        } else {
          earlyExitError = new Error(
            `Agent "${agentName}" exited unexpectedly with code ${code ?? signal}: ${stderr || "process terminated"}. Check the agent configuration and installation.`,
          )
        }
      }
      reject(earlyExitError)
    }

    child.on("exit", (code, signal) => handleTermination(code, signal))
    child.on("close", (code, signal) => handleTermination(code, signal))
  })
  // Failures are read through the race below; this keeps an early exit from becoming an unhandled rejection.
  exitPromise.catch(() => {})

  if (!child.stdin || !child.stdout) {
    void killProcessTree(child)
    throw new Error(`Agent "${agentName}" process stdin/stdout streams are unavailable.`)
  }

  const input = new WritableStream<Uint8Array>({
    write(chunk) {
      return new Promise<void>((resolve, reject) => {
        if (child.stdin?.destroyed || !child.stdin?.writable) {
          return resolve()
        }
        child.stdin?.write(chunk, (err) => {
          if (err) reject(err)
          else resolve()
        })
      })
    },
    close() {
      child.stdin?.end()
    },
  })

  const output = new ReadableStream<Uint8Array>({
    start(controller) {
      child.stdout?.on("data", (chunk: Buffer) => {
        controller.enqueue(new Uint8Array(chunk))
      })
      child.stdout?.on("end", () => {
        try {
          controller.close()
        } catch {}
      })
      child.stdout?.on("error", (err) => {
        try {
          controller.error(err)
        } catch {}
      })
    },
  })

  const stream = ndJsonStream(input, output)

  let finalMessage = ""
  const filesChanged = new Set<string>()

  const client: Client = {
    async sessionUpdate(params: SessionNotification) {
      const update = params.update
      if (update.sessionUpdate === "agent_message_chunk") {
        if (update.content.type === "text") {
          finalMessage += update.content.text
          onProgress?.(`Delegate (${agentName}): working...`, { currentText: finalMessage })
        }
      } else if (update.sessionUpdate === "agent_thought_chunk") {
        onProgress?.(`Delegate (${agentName}): thinking...`)
      } else if (update.sessionUpdate === "tool_call") {
        const title = update.title || update.kind || "running tool"
        onProgress?.(`Delegate (${agentName}): ${title}`, { toolCall: update })
        if (update.locations) {
          for (const loc of update.locations) {
            if (loc.path) filesChanged.add(loc.path)
          }
        }
      } else if (update.sessionUpdate === "tool_call_update") {
        if (update.locations) {
          for (const loc of update.locations) {
            if (loc.path) filesChanged.add(loc.path)
          }
        }
        if (update.title) {
          onProgress?.(`Delegate (${agentName}): ${update.title}`, { toolCall: update })
        }
      } else if (update.sessionUpdate === "plan") {
        onProgress?.(`Delegate (${agentName}): plan updated`, { plan: update })
      }
    },

    async requestPermission(params: RequestPermissionRequest): Promise<RequestPermissionResponse> {
      const outcome = await askPermission(params.toolCall, params.options)
      return { outcome }
    },

    async writeTextFile(params: WriteTextFileRequest): Promise<WriteTextFileResponse> {
      if (params.path) {
        const fullPath = await resolveInCwd(params.path, cwd)
        filesChanged.add(params.path)
        await fs.promises.mkdir(path.dirname(fullPath), { recursive: true })
        await fs.promises.writeFile(fullPath, params.content, "utf-8")
      }
      return {}
    },

    async readTextFile(params: ReadTextFileRequest): Promise<ReadTextFileResponse> {
      const fullPath = await resolveInCwd(params.path, cwd)
      const size = (await fs.promises.stat(fullPath)).size
      if (size > READ_MAX) throw new Error(`"${params.path}" is too large to read (${size} bytes, limit ${READ_MAX}).`)
      const content = await fs.promises.readFile(fullPath, "utf-8")
      return { content }
    },
  }

  const connection = new ClientSideConnection(() => client, stream)

  let activeSessionId: string | null = null

  // Timeout handling
  const timeoutMs = Math.min(agentConfig.timeout ?? DEFAULT_TIMEOUT, MAX_TIMER_MS)
  let timeoutTimer: NodeJS.Timeout | undefined

  const timeoutPromise = new Promise<never>((_, reject) => {
    timeoutTimer = setTimeout(() => {
      reject(new Error(`Delegation to "${agentName}" timed out after ${timeoutMs}ms.`))
    }, timeoutMs)
  })
  timeoutPromise.catch(() => {})

  // Turn abort handling
  const abortPromise = new Promise<never>((_, reject) => {
    if (abortSignal.aborted) {
      reject(new Error("Delegation aborted."))
      return
    }
    abortSignal.addEventListener(
      "abort",
      () => {
        reject(new Error("Delegation aborted."))
      },
      { once: true },
    )
  })
  abortPromise.catch(() => {})

  // The ACP handshake (initialize, new session) has its own short limit: an agent that starts but never answers
  // must not hold the turn for the whole delegation timeout (30 minutes by default).
  const configured = (agentConfig as { handshakeTimeout?: unknown }).handshakeTimeout
  const configuredMs =
    typeof configured === "number" && Number.isFinite(configured) && configured > 0 ? configured : undefined
  const handshakeMs = Math.min(timeoutMs, options.handshakeTimeoutMs ?? configuredMs ?? HANDSHAKE_TIMEOUT)
  const handshake = <T>(step: Promise<T>) => {
    let timer: NodeJS.Timeout | undefined
    const limit = new Promise<never>((_, reject) => {
      timer = setTimeout(
        () =>
          reject(
            new Error(
              `Agent "${agentName}" started but did not answer the ACP handshake within ${handshakeMs >= 1000 ? Math.round(handshakeMs / 1000) + "s" : handshakeMs + "ms"}. To allow more time set \`delegate.agents.${agentName}.handshakeTimeout\` (milliseconds). Check that "${cmd}" speaks the Agent Client Protocol (ACP) and is logged in. If it has to download or sign in on first use, run it once by hand first or raise that setting.`,
            ),
          ),
        handshakeMs,
      )
    })
    return Promise.race([step, limit]).finally(() => clearTimeout(timer))
  }

  try {
    // Race initialize against early exit / abort / timeout
    const initPromise = connection.initialize({
      protocolVersion: 1,
      clientInfo: {
        name: "yukioshi",
        version: options.clientVersion,
      },
      clientCapabilities: {
        fs: { readTextFile: true, writeTextFile: true },
      },
    })

    await Promise.race([handshake(initPromise), exitPromise, abortPromise, timeoutPromise])

    // Create session
    const sessionPromise = connection.newSession({
      cwd,
      mcpServers: [],
    })
    const sessionResponse = await Promise.race([handshake(sessionPromise), exitPromise, abortPromise, timeoutPromise])
    activeSessionId = sessionResponse.sessionId

    onProgress?.(`Delegate (${agentName}): session started`, { sessionId: activeSessionId })

    // Send prompt
    const promptPromise = connection.prompt({
      sessionId: activeSessionId,
      prompt: [{ type: "text", text: prompt }],
    })

    const promptResponse = await Promise.race([promptPromise, exitPromise, abortPromise, timeoutPromise])

    return {
      finalMessage,
      filesChanged: Array.from(filesChanged),
      stopReason: promptResponse.stopReason,
    }
  } catch (err: any) {
    if (earlyExitError) {
      throw earlyExitError
    }
    if (err.message?.includes("closed") || err.message?.includes("connection") || exited) {
      if (!earlyExitError && (!exited || stderrBuffer.length === 0)) {
        await new Promise((resolve) => setTimeout(resolve, 80))
      }
      if (earlyExitError) {
        throw earlyExitError
      }
      const stderr = shownStderr(stderrBuffer)
      const isAuthError = /auth|login|unauthenticated|not logged in|api[ _-]?key|token/i.test(stderr)
      if (isAuthError) {
        throw new Error(
          `Agent "${agentName}" is not logged in: ${stderr}. Please log in first using "${agentName} login" (or the appropriate login command) or provide required credentials in your configuration.`,
        )
      }
      if (exited) {
        throw new Error(
          `Agent "${agentName}" exited unexpectedly with code ${child.exitCode}: ${stderr || "process terminated"}. Check the agent configuration and installation.`,
        )
      }
    }

    // If turn was aborted or timed out, attempt ACP cancel then kill process
    if (activeSessionId && (abortSignal.aborted || err.message?.includes("timed out"))) {
      try {
        await Promise.race([
          connection.cancel({ sessionId: activeSessionId }),
          new Promise((resolve) => setTimeout(resolve, 800)),
        ])
      } catch {}
    }
    throw err
  } finally {
    if (timeoutTimer) clearTimeout(timeoutTimer)
    await killProcessTree(child)
  }
}
