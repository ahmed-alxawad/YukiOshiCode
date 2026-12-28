import { ProjectTrust } from "@yukioshi/core/project/trust"
import {
  batchIgnoreCheck,
  fatalWatcherStop,
  findTriggers,
  gitIgnored,
  markTaskFailed,
  promptFor,
  queueTriggers,
  removeMarker,
  stopRun,
  triggerKey,
  watchRootLostMessage,
  watchScanErrorMessage,
  watchStopMessage,
  WATCH_MAX_ATTEMPTS,
  type TaskLog,
  type Trigger,
} from "@yukioshi/core/watch/index"
import { Global } from "@yukioshi/util/global"
import { Effect, Option } from "effect"
import { EOL } from "node:os"
import { watch as fsWatch } from "node:fs"
import fs from "node:fs/promises"
import path from "node:path"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { childEnvironment } from "@yukioshi/util/child-env"

const MAX_BYTES = 1024 * 1024
const SKIP = new Set([".git", "node_modules"])
const MODES = ["review", "plan", "auto"] as const
export type WatchMode = (typeof MODES)[number]

/** The arguments of one `run` for a marker. The prompt goes last, after the flags. */
export function runArgs(mode: WatchMode, model: string | undefined, prompt: string): string[] {
  // `run` stores the mode with the session before the prompt is sent, and sends nothing when it cannot.
  return ["run", "--mode", mode, ...(model ? ["--model", model] : []), prompt]
}

async function git(cwd: string, args: string[]) {
  const proc = Bun.spawn(["git", ...args], { env: childEnvironment(), cwd, stdout: "pipe", stderr: "ignore", stdin: "ignore" })
  const out = await new Response(proc.stdout).text()
  return { code: await proc.exited, out }
}

/** How this same program starts: `bun src/index.ts` from a checkout, the binary itself otherwise. */
function selfCommand() {
  const exe = path.basename(process.execPath).toLowerCase()
  return /^(bun|node)(\.exe)?$/.test(exe) ? [process.execPath, process.argv[1]!] : [process.execPath]
}

type Outcome = "removed" | "kept" | "failed"

export default Runtime.handler(Commands.commands.watch, (input) =>
  Effect.gen(function* () {
    const mode = input.mode
    const requested = Option.getOrElse(input.dir, () => process.cwd())
    const dir = yield* Effect.promise(() => fs.realpath(path.resolve(requested)).catch(() => undefined))
    if (!dir) return yield* Effect.fail(new Error(`Folder not found: ${requested}`))
    const top = yield* Effect.promise(() => git(dir, ["rev-parse", "--show-toplevel"]).catch(() => ({ code: 1, out: "" })))
    if (top.code !== 0)
      return yield* Effect.fail(new Error("This folder is not a git repository. cd into your project and try again."))
    const root = yield* Effect.promise(() => fs.realpath(top.out.trim()))
    const trust = yield* Effect.promise(() => ProjectTrust.status(root, Global.Path.state))
    if (trust !== "trusted")
      return yield* Effect.fail(
        new Error(`${root} is not trusted. Run \`yukioshi trust ${root}\` first, then start watch again.`),
      )
    yield* Effect.promise(() =>
      watchLoop({
        root,
        dir,
        mode,
        model: Option.getOrUndefined(input.model),
        dryRun: input.dryRun,
        once: input.once,
      }),
    )
  }),
)

type Options = { root: string; dir: string; mode: WatchMode; model?: string; dryRun: boolean; once: boolean }

const println = (line: string) => process.stdout.write(line + EOL)

async function watchLoop(opts: Options) {
  const { root } = opts
  const queue: { file: string; trigger: Trigger }[] = []
  const seen: TaskLog = new Map()
  const timers = new Map<string, ReturnType<typeof setTimeout>>()
  let running = false
  let stopping = false
  let current: ReturnType<typeof Bun.spawn> | undefined
  let finish: () => void = () => {}
  const done = new Promise<void>((resolve) => (finish = resolve))

  /** Ends the loop after a fatal watcher condition (vanished root, fs.watch error) with a non-zero exit. */
  const stopLoudly = (message: string) => {
    if (stopping) return
    stopping = true
    fatalWatcherStop(message, println, finish)
  }

  const inside = (file: string) => file === root || file.startsWith(root + path.sep)

  const gitIgnores = batchIgnoreCheck((rels) => gitIgnored(root, rels))

  async function ignored(rel: string) {
    if (rel.split(path.sep).some((part) => SKIP.has(part))) return true
    return gitIgnores(rel)
  }

  async function scan(rel: string) {
    const abs = path.join(root, rel)
    const real = await fs.realpath(abs).catch(() => undefined)
    if (!real || !inside(real)) return
    const stat = await fs.stat(real).catch(() => undefined)
    if (!stat?.isFile() || stat.size > MAX_BYTES) return
    if (await ignored(rel)) return
    const content = await fs.readFile(real, "utf8").catch(() => undefined)
    if (content === undefined || content.includes("\0")) return
    queue.push(...queueTriggers(seen, rel, findTriggers(content, rel), Date.now()).map((trigger) => ({ file: rel, trigger })))
    void next()
  }

  async function next() {
    if (running) return
    const item = queue.shift()
    if (!item) return
    running = true
    const key = triggerKey(item.file, item.trigger)
    let outcome: Outcome = "failed"
    try {
      outcome = await handle(item.file, item.trigger)
    } catch (error) {
      println(`watch: ${item.file}:${item.trigger.line} failed: ${error instanceof Error ? error.message : String(error)}`)
    }
    if (outcome === "removed") seen.delete(key)
    else if (outcome === "failed" && markTaskFailed(seen, key, Date.now()))
      println(`watch: giving up on ${item.file}:${item.trigger.text} after ${WATCH_MAX_ATTEMPTS} attempts`)
    running = false
    if (opts.once) return finish()
    void next()
  }

  /** Runs the agent for one marker. The marker is removed when the run succeeds; a failed run keeps it for a retry. */
  async function handle(file: string, trigger: Trigger): Promise<Outcome> {
    println(`${opts.dryRun ? "would run" : "running"} ${trigger.kind === "ask" ? "AI?" : "AI!"} ${file}:${trigger.line}: ${trigger.text}`)
    if (opts.dryRun) return "kept"
    const proc = Bun.spawn([...selfCommand(), ...runArgs(opts.mode, opts.model, promptFor(file, trigger))], {
      cwd: root,
      stdout: "pipe",
      stderr: "inherit",
      stdin: "ignore",
    })
    current = proc
    const [out, code] = await Promise.all([new Response(proc.stdout).text(), proc.exited])
    current = undefined
    if (stopping) return "kept"
    if (code !== 0) {
      println(`watch: run exited with code ${code}; marker left in place`)
      return "failed"
    }
    const real = await fs.realpath(path.join(root, file)).catch(() => undefined)
    if (!real || !inside(real)) return "kept"
    const content = await fs.readFile(real, "utf8")
    const answer = trigger.kind === "ask" ? out.trim() : undefined
    const updated = removeMarker(content, trigger, answer)
    if (updated === undefined) {
      println(`watch: ${file}:${trigger.line} changed during the run; marker left in place`)
      return "kept"
    }
    await fs.writeFile(real, updated)
    return "removed"
  }

  const watcher = fsWatch(opts.dir, { recursive: true }, (_event, name) => {
    if (!name) {
      // Bun reports the watched root's own deletion (branch switch, rm -rf) as a nameless event and never emits "error".
      stopLoudly(watchRootLostMessage(opts.dir))
      return
    }
    const rel = path.relative(root, path.join(opts.dir, name.toString()))
    if (rel.startsWith("..") || path.isAbsolute(rel)) return
    clearTimeout(timers.get(rel))
    timers.set(
      rel,
      setTimeout(() => {
        timers.delete(rel)
        void scan(rel).catch((error) => println(watchScanErrorMessage(rel, error)))
      }, 300),
    )
  })
  watcher.on("error", (error) => stopLoudly(watchStopMessage(error)))
  println(
    `Watching ${opts.dir} for AI! and AI? comments (${opts.dryRun ? "dry run, " : ""}mode ${opts.mode}). Press Ctrl+C to stop.`,
  )
  const stop = () => {
    stopping = true
    stopRun(current, queue, finish)
  }
  process.once("SIGINT", stop)
  process.once("SIGTERM", stop)
  await done
  watcher.close()
  for (const timer of timers.values()) clearTimeout(timer)
}
