import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process"
import { rmSync } from "node:fs"
import { createInterface } from "node:readline"
import { childEnvironment } from "@yukioshi/util/child-env"

/**
 * Client of the yukioshi-browser program: JSON-RPC lines over its stdio (MCP tools plus the two client requests
 * `yukioshi/effect` and `yukioshi/grant`). The program starts on the first request and stops after `idleMs` without
 * one, or when `stop` is called. Grants are kept here, so a restarted program gets them again as start arguments.
 */
export interface Options {
  readonly program: string
  /** A fresh folder for the browser's session; the program removes its contents when it ends. */
  readonly state: string
  readonly headed: boolean
  /** The Brave, Chrome, Chromium or Edge program the browser starts. Unset: the program searches for an installed one. */
  readonly executable?: string
  /** Time zone of the pages (IANA name). Unset: this machine's own, see `userTimeZone`. */
  readonly timeZone?: string
  /** Language of the pages (tag such as en-US). Unset: this machine's own, see `userLanguage`. */
  readonly language?: string
  readonly idleMs?: number
  /** Milliseconds before a request with no answer fails. */
  readonly timeoutMs?: number
}

/** The time zone of this machine as Intl reports it, for example `Europe/Berlin`. */
export function userTimeZone(): string | undefined {
  return Intl.DateTimeFormat().resolvedOptions().timeZone || undefined
}

/** The language of this machine as Intl reports it, for example `en-US`. */
export function userLanguage(): string | undefined {
  return Intl.DateTimeFormat().resolvedOptions().locale || undefined
}

export interface Effect {
  readonly permission: string
  readonly ask: boolean
}

interface Pending {
  readonly resolve: (value: unknown) => void
  readonly reject: (error: Error) => void
  readonly timer: ReturnType<typeof setTimeout>
}

const PROTOCOL = "2025-06-18"
const IDLE_MS = 10 * 60 * 1000
const TIMEOUT_MS = 120 * 1000
const KILL_AFTER_MS = 5 * 1000

export class Browser {
  private child: ChildProcessWithoutNullStreams | undefined
  private starting: Promise<void> | undefined
  private nextID = 1
  private readonly pending = new Map<number, Pending>()
  private idle: ReturnType<typeof setTimeout> | undefined
  /** Grants for `host:port` (IPv6 without brackets), kept across restarts of the program. */
  private readonly granted_ = new Set<string>()
  /** Whether the user holds the browser (see `handoff`): a restarted program then also shows its window. */
  private held_ = false

  constructor(private readonly options: Options) {}

  /** Whether the program runs now. */
  get running() {
    return this.child !== undefined
  }

  /** The program's answer for one tool call: which permission it needs and whether it must be asked for. */
  async effect(name: string, args: Record<string, unknown>): Promise<Effect> {
    const result = (await this.request("yukioshi/effect", { name, arguments: args })) as Effect
    if (typeof result?.permission !== "string" || typeof result.ask !== "boolean") {
      throw new Error("the browser program gave no permission answer")
    }
    return result
  }

  /** Whether `host:port` was granted to this program (a grant is kept until the browser is stopped and restarted). */
  granted(host: string, port: number): boolean {
    return this.granted_.has(`${host}:${port}`)
  }

  /** Records a grant for one address. Call only after the user allowed it; the caller never passes page data here. */
  async grant(host: string, port: number): Promise<void> {
    const key = `${host}:${port}`
    if (this.granted_.has(key)) return
    await this.request("yukioshi/grant", { host, port })
    this.granted_.add(key)
  }

  /**
   * Fills a saved sign-in into the password field of the current page at `origin` (the program checks the page and
   * the frame again). Only the client sends this, after the user's answer; the model has no request for it. The
   * password is not echoed back: the answer says only that it was filled.
   */
  async login(origin: string, password: string, username?: string): Promise<void> {
    const params = username === undefined ? { origin, password } : { origin, password, username }
    const result = (await this.request("yukioshi/login", params)) as { filled?: unknown }
    if (result?.filled !== true) throw new Error("the browser did not fill the sign-in")
  }

  /**
   * Hands the browser to the user (`held: true`) or takes it back (`held: false`). Only the client sends this: the model
   * has no tool for it. While held the program refuses the model's calls and reads no page.
   */
  async handoff(held: boolean): Promise<void> {
    const result = (await this.request("yukioshi/handoff", { held })) as { held?: unknown }
    if (result?.held !== held) throw new Error("the browser program did not take the handoff")
    this.held_ = held
    // A held browser is not ended for being idle: the user is using it (the program keeps it the same way).
    this.touch()
  }

  /** Runs one tool. `approved` is set only after the permission system allowed an effect that needs it. */
  async call(name: string, args: Record<string, unknown>, approved: boolean): Promise<string> {
    const meta = approved ? { "yukioshi/approved": true } : undefined
    const result = (await this.request("tools/call", { name, arguments: args, ...(meta ? { _meta: meta } : {}) })) as {
      content?: Array<{ type: string; text?: string }>
      isError?: boolean
    }
    const text = (result.content ?? []).map((part) => (part.type === "text" ? (part.text ?? "") : "")).join("\n")
    if (result.isError) throw new Error(text || "the browser tool failed")
    return text
  }

  /**
   * Ends the program: its stdin closes, and it is killed if it does not end. Resolves once it has ended, so the caller
   * knows its session folder is no longer written.
   */
  stop(): Promise<void> {
    if (this.idle !== undefined) clearTimeout(this.idle)
    this.idle = undefined
    const child = this.child
    this.child = undefined
    this.starting = undefined
    this.fail(new Error("the browser stopped"))
    return child === undefined ? Promise.resolve() : terminate(child)
  }

  /** Stops the program for good and removes the session folder. The browser can still be used: it starts again. */
  async dispose(): Promise<void> {
    await this.stop()
    rmSync(this.options.state, { recursive: true, force: true })
  }

  private request(method: string, params: unknown): Promise<unknown> {
    return this.ensure().then(
      () =>
        new Promise((resolve, reject) => {
          const child = this.child
          if (child === undefined) return reject(new Error("the browser is not running"))
          const id = this.nextID++
          const timer = setTimeout(() => {
            this.pending.delete(id)
            reject(new Error(`the browser did not answer ${method}`))
          }, this.options.timeoutMs ?? TIMEOUT_MS)
          this.pending.set(id, { resolve, reject, timer })
          child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n")
          this.touch()
        }),
    )
  }

  private ensure(): Promise<void> {
    if (this.child !== undefined) return this.starting ?? Promise.resolve()
    this.starting = this.start()
    return this.starting
  }

  private async start(): Promise<void> {
    const args = ["--state", this.options.state]
    if (this.options.headed || this.held_) args.push("--headed")
    // A program started again while the user holds the browser must start held, or it would answer the model's calls.
    if (this.held_) args.push("--held")
    if (this.options.executable !== undefined) args.push("--browser", this.options.executable)
    // The user's own time zone and language, never a project's, a page's or a tool's.
    const timeZone = this.options.timeZone ?? userTimeZone()
    if (timeZone !== undefined) args.push("--time-zone", timeZone)
    const language = this.options.language ?? userLanguage()
    if (language !== undefined) args.push("--language", language)
    for (const key of this.granted_) args.push("--grant", key)
    const child = spawn(this.options.program, args, { stdio: ["pipe", "pipe", "pipe"], windowsHide: true, env: childEnvironment() })
    this.child = child
    child.on("error", (error) => this.dropped(child, error))
    child.on("exit", () => this.dropped(child, new Error("the browser program ended")))
    child.stderr.resume()
    createInterface({ input: child.stdout }).on("line", (line) => this.receive(line))
    this.touch()
    try {
      await this.send(child, "initialize", {
        protocolVersion: PROTOCOL,
        capabilities: {},
        clientInfo: { name: "yukioshi", version: "1" },
      })
    } catch (error) {
      // A failed handshake leaves no program recorded as running, so the next request starts a new one.
      this.dropped(child, error instanceof Error ? error : new Error(String(error)))
      await terminate(child)
      throw error
    }
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n")
  }

  /** One request before `child` is recorded as running (the handshake). */
  private send(child: ChildProcessWithoutNullStreams, method: string, params: unknown): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const id = this.nextID++
      const timer = setTimeout(() => {
        this.pending.delete(id)
        reject(new Error(`the browser did not answer ${method}`))
      }, this.options.timeoutMs ?? TIMEOUT_MS)
      this.pending.set(id, { resolve, reject, timer })
      child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n")
    })
  }

  private receive(line: string): void {
    let message: { id?: number; result?: unknown; error?: { message?: string } }
    try {
      message = JSON.parse(line)
    } catch {
      return
    }
    if (message.id === undefined) return
    const waiting = this.pending.get(message.id)
    if (waiting === undefined) return
    this.pending.delete(message.id)
    clearTimeout(waiting.timer)
    if (message.error) waiting.reject(new Error(message.error.message ?? "the browser refused the request"))
    else waiting.resolve(message.result)
  }

  private dropped(child: ChildProcessWithoutNullStreams, error: Error): void {
    if (this.child !== child) return
    this.child = undefined
    this.starting = undefined
    if (this.idle !== undefined) clearTimeout(this.idle)
    this.idle = undefined
    this.fail(error)
  }

  private fail(error: Error): void {
    for (const [id, waiting] of this.pending) {
      clearTimeout(waiting.timer)
      this.pending.delete(id)
      waiting.reject(error)
    }
  }

  private touch(): void {
    if (this.idle !== undefined) clearTimeout(this.idle)
    this.idle = undefined
    if (this.held_) return
    this.idle = setTimeout(() => this.stop(), this.options.idleMs ?? IDLE_MS)
    this.idle.unref()
  }
}

/**
 * Closes a program's stdin and waits for it to end: SIGTERM after KILL_AFTER_MS, SIGKILL after as long again. Resolves
 * at once for a program that has ended or never started.
 */
function terminate(child: ChildProcessWithoutNullStreams): Promise<void> {
  return new Promise((resolve) => {
    if (child.pid === undefined || child.exitCode !== null || child.signalCode !== null) return resolve()
    const timers: ReturnType<typeof setTimeout>[] = []
    child.once("exit", () => {
      for (const timer of timers) clearTimeout(timer)
      resolve()
    })
    child.stdin.end()
    timers.push(setTimeout(() => child.kill("SIGTERM"), KILL_AFTER_MS))
    timers.push(setTimeout(() => child.kill("SIGKILL"), 2 * KILL_AFTER_MS))
  })
}

/** The host and port of an `open:<host>:<port>` permission (IPv6 without brackets), or undefined for other ones. */
export function openTarget(permission: string): { readonly host: string; readonly port: number } | undefined {
  const match = /^open:(\[([^\]]+)\]|[^:]+):(\d+)$/.exec(permission)
  if (match === null) return undefined
  return { host: match[2] ?? match[1]!, port: Number(match[3]) }
}
