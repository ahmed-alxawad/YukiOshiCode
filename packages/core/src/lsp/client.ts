// One language server process for one project root: start, sync open files, collect diagnostics, answer requests.
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process"
import { readFile } from "node:fs/promises"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { ChildRegistry } from "@yukioshi/util/child-registry"
import { languageID } from "./language.js"
import { connect, type Connection } from "./rpc.js"
import { childEnvironment } from "@yukioshi/util/child-env"

export interface Position {
  readonly line: number
  readonly character: number
}

export interface Range {
  readonly start: Position
  readonly end: Position
}

export interface Diagnostic {
  readonly range: Range
  /** 1 error, 2 warning, 3 information, 4 hint. */
  readonly severity?: 1 | 2 | 3 | 4
  readonly message: string
  readonly source?: string
  readonly code?: string | number
}

const DEBOUNCE_MS = 150
const DIAGNOSTIC_WAIT_MS = 5_000
const INITIALIZE_TIMEOUT_MS = 45_000
const REQUEST_TIMEOUT_MS = 10_000
const SHUTDOWN_TIMEOUT_MS = 2_000
const STDERR_TAIL = 2_000

export interface Input {
  readonly serverID: string
  readonly command: readonly string[]
  readonly env?: Readonly<Record<string, string>>
  readonly initialization?: Readonly<Record<string, unknown>>
  readonly root: string
}

export interface Info {
  readonly serverID: string
  readonly root: string
  readonly process: ChildProcessWithoutNullStreams
  alive(): boolean
  /** Sends the file's current text to the server. With `wait`, resolves once diagnostics arrive or the wait runs out. */
  touch(file: string, wait: boolean): Promise<void>
  /** Diagnostics the server last published, keyed by absolute path. */
  diagnostics(): Record<string, Diagnostic[]>
  request(method: string, params: unknown): Promise<unknown>
  shutdown(): Promise<void>
}

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms))

export function fileURI(file: string) {
  return pathToFileURL(path.resolve(file)).href
}

export async function create(input: Input): Promise<Info> {
  const [program, ...args] = input.command
  if (!program) throw new Error(`language server ${input.serverID} has no command`)
  const proc = spawn(program, args, {
    cwd: input.root,
    env: childEnvironment({ extra: input.env }),
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  })
  ChildRegistry.track(proc, false, true)

  let stderr = ""
  let alive = true
  proc.stderr.on("data", (chunk: Buffer) => {
    stderr = (stderr + chunk.toString("utf8")).slice(-STDERR_TAIL)
  })
  const exited = new Promise<never>((_, reject) => {
    proc.once("error", (error) => {
      alive = false
      reject(error)
    })
    proc.once("exit", (code) => {
      alive = false
      reject(new Error(`${input.serverID} exited with code ${code ?? "signal"}: ${stderr.trim()}`))
    })
  })
  exited.catch(() => {})

  const connection: Connection = connect(proc.stdout, proc.stdin)
  connection.closed.then(() => {
    alive = false
  })

  const diagnostics = new Map<string, Diagnostic[]>()
  const waiters = new Map<string, Array<() => void>>()
  const open = new Map<string, number>()
  const folders = [{ uri: fileURI(input.root), name: path.basename(input.root) }]

  const notifyWaiters = (file: string) => {
    const list = waiters.get(file)
    if (!list) return
    waiters.delete(file)
    for (const done of list) done()
  }

  connection.onNotification((method, params) => {
    if (method !== "textDocument/publishDiagnostics") return
    const item = params as { uri?: string; diagnostics?: Diagnostic[] }
    if (typeof item.uri !== "string") return
    if (!item.uri.startsWith("file:")) return
    const file = path.resolve(fileURLToPath(item.uri))
    diagnostics.set(file, Array.isArray(item.diagnostics) ? item.diagnostics : [])
    setTimeout(() => notifyWaiters(file), DEBOUNCE_MS)
  })

  connection.onRequest((method, params) => {
    switch (method) {
      case "workspace/configuration": {
        const items = (params as { items?: Array<{ section?: string }> }).items ?? []
        return items.map((item) => {
          const section = item.section ?? ""
          return input.initialization?.[section] ?? null
        })
      }
      case "workspace/workspaceFolders":
        return folders
      // A server may not change files through the client: the model edits files with its own tools.
      case "workspace/applyEdit":
        return { applied: false }
      case "client/registerCapability":
      case "client/unregisterCapability":
      case "window/workDoneProgress/create":
      case "window/showMessageRequest":
        return null
      default:
        return null
    }
  })

  const shutdown = async () => {
    if (!alive) return
    await connection.request("shutdown", undefined, SHUTDOWN_TIMEOUT_MS).catch(() => undefined)
    connection.notify("exit", undefined)
    connection.close()
    if (!alive) return
    // Waits for the process: until it is gone Windows keeps its folder locked.
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        proc.kill()
        resolve()
      }, SHUTDOWN_TIMEOUT_MS)
      proc.once("exit", () => {
        clearTimeout(timer)
        resolve()
      })
    })
  }

  try {
    await Promise.race([
      connection.request(
        "initialize",
        {
          processId: process.pid,
          rootUri: fileURI(input.root),
          workspaceFolders: folders,
          initializationOptions: input.initialization,
          capabilities: {
            workspace: { configuration: true, workspaceFolders: true },
            textDocument: {
              synchronization: { didSave: true, willSave: false, willSaveWaitUntil: false },
              publishDiagnostics: { relatedInformation: true, versionSupport: true },
              hover: { contentFormat: ["markdown", "plaintext"] },
              definition: { linkSupport: true },
              references: {},
              implementation: { linkSupport: true },
              documentSymbol: { hierarchicalDocumentSymbolSupport: true },
              callHierarchy: { dynamicRegistration: false },
            },
          },
        },
        INITIALIZE_TIMEOUT_MS,
      ),
      exited,
    ])
    connection.notify("initialized", {})
  } catch (error) {
    proc.kill()
    throw error
  }

  const touch = async (file: string, wait: boolean) => {
    const abs = path.resolve(file)
    const text = await readFile(abs, "utf8").catch(() => undefined)
    if (text === undefined) return
    const uri = fileURI(abs)
    const waiting = wait
      ? new Promise<void>((resolve) => {
          const timer = setTimeout(resolve, DIAGNOSTIC_WAIT_MS)
          const list = waiters.get(abs) ?? []
          list.push(() => {
            clearTimeout(timer)
            resolve()
          })
          waiters.set(abs, list)
        })
      : undefined
    const version = open.get(abs)
    if (version === undefined) {
      open.set(abs, 0)
      connection.notify("textDocument/didOpen", {
        textDocument: { uri, languageId: languageID(abs), version: 0, text },
      })
    } else {
      open.set(abs, version + 1)
      connection.notify("textDocument/didChange", {
        textDocument: { uri, version: version + 1 },
        contentChanges: [{ text }],
      })
      connection.notify("textDocument/didSave", { textDocument: { uri } })
    }
    if (waiting) await waiting
    await sleep(0)
  }

  return {
    serverID: input.serverID,
    root: input.root,
    process: proc,
    alive: () => alive,
    touch,
    diagnostics: () => Object.fromEntries(diagnostics),
    request: (method, params) => connection.request(method, params, REQUEST_TIMEOUT_MS),
    shutdown,
  }
}
