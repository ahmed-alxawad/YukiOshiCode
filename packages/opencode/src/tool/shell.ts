import { Effect, Fiber, Schema, Stream } from "effect"
import os from "os"
import { createWriteStream } from "node:fs"
import * as Tool from "./tool"
import path from "path"
import { containsPath, type InstanceContext } from "../project/instance-context"
import { InstanceState } from "@/effect/instance-state"
import { lazy } from "@/util/lazy"
import { Language, type Node } from "web-tree-sitter"

import { FSUtil } from "@yukioshi/core/fs-util"
import * as Sandbox from "@yukioshi/sandbox"
import { fileURLToPath } from "url"
import { Config } from "@/config/config"
import { RuntimeFlags } from "@/effect/runtime-flags"
import { Shell } from "@yukioshi/core/shell"
import { ShellID } from "./shell/id"
import { sandboxProfile } from "./sandbox-profile"
import * as ShellBackend from "./shell-backend"

import * as Truncate from "./truncate"
import { Plugin } from "@/plugin"
import { ChildProcess } from "effect/unstable/process"
import { ChildProcessSpawner } from "effect/unstable/process/ChildProcessSpawner"
import { ShellPrompt, type Parameters } from "./shell/prompt"
import { BashArity } from "@/permission/arity"
import { Redact } from "@yukioshi/core/redact"
import { SafetyGuards } from "@yukioshi/core/permission/guards"
import { PermissionV1 } from "@yukioshi/core/v1/permission"
import { BackgroundShell } from "@/background/shell"
import { auditJob, backgroundShell } from "./background-shell"

export { Parameters } from "./shell/prompt"

const MAX_METADATA_LENGTH = 30_000
const CWD = new Set(["cd", "chdir", "popd", "pushd", "push-location", "set-location"])
const FILES = new Set([
  ...CWD,
  "rm",
  "cp",
  "mv",
  "mkdir",
  "touch",
  "chmod",
  "chown",
  "tee",
  "cat",
  // Leave PowerShell aliases out for now. Common ones like cat/cp/mv/rm/mkdir
  // already hit the entries above, and alias normalization should happen in one
  // place later so we do not risk double-prompting.
  "get-content",
  "set-content",
  "add-content",
  "copy-item",
  "move-item",
  "remove-item",
  "new-item",
  "rename-item",
])
// File commands above that only read or change directory.
const READS = new Set([...CWD, "cat", "get-content", "dir", "type"])
const CMD_FILES = new Set([
  "copy",
  "del",
  "dir",
  "erase",
  "md",
  "mkdir",
  "move",
  "rd",
  "ren",
  "rename",
  "rmdir",
  "type",
])
const FLAGS = new Set(["-destination", "-literalpath", "-path"])
const SWITCHES = new Set(["-confirm", "-debug", "-force", "-nonewline", "-recurse", "-verbose", "-whatif"])

type Part = {
  type: string
  text: string
}

type Scan = {
  dirs: Set<string>
  patterns: Set<string>
  always: Set<string>
  /** Files outside the project the command may change: redirect targets and file-command operands. */
  writes: Set<string>
}

type Chunk = {
  text: string
  size: number
}

const resolveWasm = (asset: string) => {
  if (asset.startsWith("file://")) return fileURLToPath(asset)
  if (asset.startsWith("/") || /^[a-z]:/i.test(asset)) return asset
  const url = new URL(asset, import.meta.url)
  return fileURLToPath(url)
}

function parts(node: Node) {
  const out: Part[] = []
  for (let i = 0; i < node.childCount; i++) {
    const child = node.child(i)
    if (!child) continue
    if (child.type === "command_elements") {
      for (let j = 0; j < child.childCount; j++) {
        const item = child.child(j)
        if (!item || item.type === "command_argument_sep" || item.type === "redirection") continue
        out.push({ type: item.type, text: item.text })
      }
      continue
    }
    if (
      child.type !== "command_name" &&
      child.type !== "command_name_expr" &&
      child.type !== "word" &&
      child.type !== "string" &&
      child.type !== "raw_string" &&
      child.type !== "concatenation"
    ) {
      continue
    }
    out.push({ type: child.type, text: child.text })
  }
  return out
}

function source(node: Node) {
  return (node.parent?.type === "redirected_statement" ? node.parent.text : node.text).trim()
}

function commands(node: Node) {
  return node.descendantsOfType("command").filter((child): child is Node => Boolean(child))
}

function unquote(text: string) {
  if (text.length < 2) return text
  const first = text[0]
  const last = text[text.length - 1]
  if ((first === '"' || first === "'") && first === last) return text.slice(1, -1)
  return text
}

function home(text: string) {
  if (text === "~") return os.homedir()
  if (text.startsWith("~/") || text.startsWith("~\\")) return path.join(os.homedir(), text.slice(2))
  return text
}

function envValue(key: string) {
  if (process.platform !== "win32") return process.env[key]
  const name = Object.keys(process.env).find((item) => item.toLowerCase() === key.toLowerCase())
  return name ? process.env[name] : undefined
}

function auto(key: string, cwd: string, shell: string) {
  const name = key.toUpperCase()
  if (name === "HOME") return os.homedir()
  if (name === "PWD") return cwd
  if (name === "PSHOME") return path.dirname(shell)
}

function expand(text: string, cwd: string, shell: string) {
  const out = unquote(text)
    .replace(/\$\{env:([^}]+)\}/gi, (_, key: string) => envValue(key) || "")
    .replace(/\$env:([A-Za-z_][A-Za-z0-9_]*)/gi, (_, key: string) => envValue(key) || "")
    .replace(/\$(HOME|PWD|PSHOME)(?=$|[\\/])/gi, (_, key: string) => auto(key, cwd, shell) || "")
  return home(out)
}

function provider(text: string) {
  const match = text.match(/^([A-Za-z]+)::(.*)$/)
  if (match) {
    if (match[1].toLowerCase() !== "filesystem") return
    return match[2]
  }
  const prefix = text.match(/^([A-Za-z]+):(.*)$/)
  if (!prefix) return text
  if (prefix[1].length === 1) return text
  return
}

function dynamic(text: string, ps: boolean) {
  if (text.startsWith("(") || text.startsWith("@(")) return true
  if (text.includes("$(") || text.includes("${") || text.includes("`")) return true
  if (ps) return /\$(?!env:)/i.test(text)
  return text.includes("$")
}

function prefix(text: string) {
  const match = /[?*[]/.exec(text)
  if (!match) return text
  if (match.index === 0) return
  return text.slice(0, match.index)
}

function pathArgs(list: Part[], ps: boolean, cmd = false) {
  if (!ps) {
    return list
      .slice(1)
      .filter(
        (item) =>
          !item.text.startsWith("-") &&
          !(cmd && item.text.startsWith("/")) &&
          !(list[0]?.text === "chmod" && item.text.startsWith("+")),
      )
      .map((item) => item.text)
  }

  const out: string[] = []
  let want = false
  for (const item of list.slice(1)) {
    if (want) {
      out.push(item.text)
      want = false
      continue
    }
    if (item.type === "command_parameter") {
      const flag = item.text.toLowerCase()
      if (SWITCHES.has(flag)) continue
      want = FLAGS.has(flag)
      continue
    }
    out.push(item.text)
  }
  return out
}

function preview(text: string) {
  if (text.length <= MAX_METADATA_LENGTH) return text
  return "...\n\n" + text.slice(-MAX_METADATA_LENGTH)
}

function tail(text: string, maxLines: number, maxBytes: number) {
  const lines = text.split("\n")
  if (lines.length <= maxLines && Buffer.byteLength(text, "utf-8") <= maxBytes) {
    return {
      text,
      cut: false,
    }
  }

  const out: string[] = []
  let bytes = 0
  for (let i = lines.length - 1; i >= 0 && out.length < maxLines; i--) {
    const size = Buffer.byteLength(lines[i], "utf-8") + (out.length > 0 ? 1 : 0)
    if (bytes + size > maxBytes) {
      if (out.length === 0) {
        const buf = Buffer.from(lines[i], "utf-8")
        let start = buf.length - maxBytes
        if (start < 0) start = 0
        while (start < buf.length && (buf[start] & 0xc0) === 0x80) start++
        out.unshift(buf.subarray(start).toString("utf-8"))
      }
      break
    }
    out.unshift(lines[i])
    bytes += size
  }
  return {
    text: out.join("\n"),
    cut: true,
  }
}

const parse = Effect.fn("ShellTool.parse")(function* (command: string, ps: boolean) {
  const tree = yield* Effect.promise(() => parser().then((p) => (ps ? p.ps : p.bash).parse(command)))
  if (!tree) throw new Error("Failed to parse command")
  return tree
})

type AskPermission = (
  request: Omit<PermissionV1.Request, "id" | "sessionID" | "tool">,
) => Effect.Effect<void, PermissionV1.Error>

const ask = Effect.fn("ShellTool.ask")(function* (
  askPermission: AskPermission,
  scan: Scan,
  command: string,
  background = false,
) {
  // The same protected paths the file tools refuse (YukiOshi's own config and trust store, ~/.ssh, ...).
  const refused = SafetyGuards.check("write", Array.from(scan.writes))
  if (refused) return yield* Effect.die(new Error(refused.reason))

  if (scan.dirs.size > 0) {
    const directories = Array.from(scan.dirs)
    const globs = directories.map((dir) => {
      if (process.platform === "win32") return FSUtil.normalizePathPattern(path.join(dir, "*"))
      return path.join(dir, "*")
    })
    yield* askPermission({
      permission: "external_directory",
      patterns: globs,
      always: globs,
      metadata: {
        command,
        directories,
        patterns: globs,
        ...(background ? { background: true } : {}),
      },
    })
  }

  if (scan.patterns.size === 0) return
  yield* askPermission({
    permission: ShellID.ToolID,
    patterns: Array.from(scan.patterns),
    always: Array.from(scan.always),
    metadata: {
      command,
      ...(background ? { background: true } : {}),
    },
  })
})

/**
 * Asks for permission before a command runs. The shell tool and the `!` prompt command both
 * call it, so one command meets the same deny, ask and allow rules in either place.
 */
export const authorizeCommand = Effect.fn("ShellTool.authorizeCommand")(function* (
  input: { command: string; cwd: string; shell: string; instance: InstanceContext; background?: boolean },
  askPermission: AskPermission,
) {
  const ps = Shell.ps(input.shell)
  yield* Effect.scoped(
    Effect.gen(function* () {
      const tree = yield* Effect.acquireRelease(parse(input.command, ps), (tree) => Effect.sync(() => tree.delete()))
      const scan = yield* collect(tree.rootNode, input.cwd, ps, input.shell, input.instance)
      if (!containsPath(input.cwd, input.instance)) scan.dirs.add(input.cwd)
      yield* ask(askPermission, scan, input.command, input.background === true)
    }),
  )
})

function cmd(shell: string, command: string, cwd: string, env: NodeJS.ProcessEnv, killOnExit: boolean) {
  if (process.platform === "win32" && Shell.ps(shell)) {
    return ChildProcess.make(
      shell,
      ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", command],
      Object.assign({ cwd, env, stdin: "ignore" as const, detached: false }, { killOnExit }),
    )
  }

  return ChildProcess.make(
    command,
    [],
    Object.assign(
      { shell, cwd, env, stdin: "ignore" as const, detached: process.platform !== "win32" },
      { killOnExit },
    ),
  )
}
const parser = lazy(async () => {
  const { Parser } = await import("web-tree-sitter")
  const { default: treeWasm } = await import("web-tree-sitter/tree-sitter.wasm" as string, {
    with: { type: "wasm" },
  })
  const treePath = resolveWasm(treeWasm)
  await Parser.init({
    locateFile() {
      return treePath
    },
  })
  const { default: bashWasm } = await import("tree-sitter-bash/tree-sitter-bash.wasm" as string, {
    with: { type: "wasm" },
  })
  const { default: psWasm } = await import("tree-sitter-powershell/tree-sitter-powershell.wasm" as string, {
    with: { type: "wasm" },
  })
  const bashPath = resolveWasm(bashWasm)
  const psPath = resolveWasm(psWasm)
  const [bashLanguage, psLanguage] = await Promise.all([Language.load(bashPath), Language.load(psPath)])
  const bash = new Parser()
  bash.setLanguage(bashLanguage)
  const ps = new Parser()
  ps.setLanguage(psLanguage)
  return { bash, ps }
})

// A process can exit while its last chunks still wait in the pipe. Waiting for the
// reader briefly keeps them; a background process that keeps the pipe open only
// costs this much extra time.
const OUTPUT_DRAIN = "1 second"
const drainOutput = <A, E>(reader: Fiber.Fiber<A, E>) =>
  Fiber.await(reader).pipe(Effect.timeout(OUTPUT_DRAIN), Effect.ignore)

const cygpath = Effect.fn("ShellTool.cygpath")(function* (shell: string, text: string) {
  const spawner = yield* ChildProcessSpawner
  const lines = yield* spawner
    .lines(ChildProcess.make(shell, ["-lc", 'cygpath -w -- "$1"', "_", text]))
    .pipe(Effect.catch(() => Effect.succeed([] as string[])))
  const file = lines[0]?.trim()
  if (!file) return
  return FSUtil.normalizePath(file)
})

const resolvePath = Effect.fn("ShellTool.resolvePath")(function* (text: string, root: string, shell: string) {
  if (process.platform === "win32") {
    if (Shell.posix(shell) && text.startsWith("/") && FSUtil.windowsPath(text) === text) {
      const file = yield* cygpath(shell, text)
      if (file) return file
    }
    return FSUtil.normalizePath(path.resolve(root, FSUtil.windowsPath(text)))
  }
  return path.resolve(root, text)
})

const argPath = Effect.fn("ShellTool.argPath")(function* (arg: string, cwd: string, ps: boolean, shell: string) {
  const text = ps ? expand(arg, cwd, shell) : home(unquote(arg))
  const file = text && prefix(text)
  if (!file || dynamic(file, ps)) return
  const next = ps ? provider(file) : file
  if (!next) return
  return yield* resolvePath(next, cwd, shell)
})

const collect = Effect.fn("ShellTool.collect")(function* (
  root: Node,
  cwd: string,
  ps: boolean,
  shell: string,
  instance: InstanceContext,
) {
  const fs = yield* FSUtil.Service
  const scan: Scan = {
    dirs: new Set<string>(),
    patterns: new Set<string>(),
    always: new Set<string>(),
    writes: new Set<string>(),
  }
  const shellKind = ShellID.toKind(Shell.name(shell))

  for (const node of commands(root)) {
    const command = parts(node)
    const tokens = command.map((item) => item.text)
    const cmd = ps || shellKind === "cmd" ? tokens[0]?.toLowerCase() : tokens[0]

    if (cmd && (FILES.has(cmd) || (shellKind === "cmd" && CMD_FILES.has(cmd)))) {
      for (const arg of pathArgs(command, ps, shellKind === "cmd")) {
        const resolved = yield* argPath(arg, cwd, ps, shell)
        yield* Effect.logInfo("resolved path", { arg, resolved })
        if (!resolved || containsPath(resolved, instance)) continue
        if (!READS.has(cmd)) scan.writes.add(resolved)
        const dir = (yield* fs.isDir(resolved)) ? resolved : path.dirname(resolved)
        scan.dirs.add(dir)
      }
    }

    if (tokens.length && (!cmd || !CWD.has(cmd))) {
      scan.patterns.add(source(node))
      // Also check the plain form, so `command rm`, `\\rm` or `git -C . push` meet the same deny rules.
      const plain = BashArity.normalize(tokens)
      if (plain) scan.patterns.add(plain)
      scan.always.add(BashArity.always(tokens))
    }
  }

  if (!ps) {
    for (const redirect of root.descendantsOfType("file_redirect")) {
      const target = redirect?.childForFieldName("destination")
      if (!target || !redirect!.text.includes(">")) continue
      const resolved = yield* argPath(target.text, cwd, ps, shell)
      if (resolved && !containsPath(resolved, instance)) scan.writes.add(resolved)
    }
  }

  return scan
})

export const ShellTool = Tool.define(
  ShellID.ToolID,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const spawner = yield* ChildProcessSpawner
    const fs = yield* FSUtil.Service
    const trunc = yield* Truncate.Service
    const plugin = yield* Plugin.Service
    const flags = yield* RuntimeFlags.Service
    const defaultTimeoutMs = flags.bashDefaultTimeoutMs ?? 2 * 60 * 1000
    const globalShell = yield* config.getGlobal()
    const killOnExit = typeof globalShell.shell === "object" && globalShell.shell.kill_on_exit === true
    // Remote backends come from the user's global config only (project config is stripped of them).
    const backendConfig: ShellBackend.Config | undefined =
      typeof globalShell.shell === "object" ? (globalShell.shell as ShellBackend.Config) : undefined

    /** The command to spawn: local (optionally sandboxed), or the docker/ssh client for the configured backend. */
    const buildCommand = Effect.fnUntraced(function* (
      input: { shell: string; command: string; cwd: string; env: NodeJS.ProcessEnv },
      instance: InstanceContext,
      sandbox: Sandbox.Profile | undefined,
    ) {
      const remote = ShellBackend.active(backendConfig)
      if (!remote) {
        const local = cmd(input.shell, input.command, input.cwd, input.env, killOnExit)
        return sandbox ? yield* Sandbox.prepareCommand(local, input.cwd, input.env) : local
      }
      ShellBackend.check(backendConfig, sandbox !== undefined)
      const root = instance.worktree === "/" ? instance.directory : instance.worktree
      const plan = ShellBackend.plan(backendConfig!, { command: input.command, cwd: input.cwd, env: input.env, root })
      if (plan.container) {
        const name = plan.container
        yield* Effect.addFinalizer(() => Effect.sync(() => ShellBackend.killContainer(name, plan.env)))
      }
      return ChildProcess.make(plan.file, plan.args, {
        cwd: input.cwd,
        env: plan.env,
        extendEnv: false,
        stdin: "ignore" as const,
        detached: process.platform !== "win32",
        killOnExit,
      } as any)
    })

    const shellEnv = Effect.fn("ShellTool.shellEnv")(function* (ctx: Tool.Context, cwd: string) {
      const extra = yield* plugin.trigger(
        "shell.env",
        { cwd, sessionID: ctx.sessionID, callID: ctx.callID },
        { env: {} },
      )
      return {
        ...process.env,
        ...extra.env,
      }
    })

    const run = Effect.fn("ShellTool.run")(function* (
      input: {
        shell: string
        command: string
        cwd: string
        env: NodeJS.ProcessEnv
        timeout: number
      },
      ctx: Tool.Context,
      instance: InstanceContext,
    ) {
      const cfg = yield* config.get()
      const sandbox = cfg.sandbox?.enabled ? sandboxProfile(instance, cfg.sandbox) : undefined
      const limits = yield* trunc.limits()
      const keep = limits.maxBytes * 2
      let full = ""
      let last = ""
      const list: Chunk[] = []
      let used = 0
      let file = ""
      let sink: ReturnType<typeof createWriteStream> | undefined
      let cut = false
      let expired = false
      let aborted = false

      const closeSink = Effect.fnUntraced(function* () {
        const stream = sink
        if (!stream) return
        sink = undefined
        if (stream.destroyed || stream.closed) return
        yield* Effect.promise(
          () =>
            new Promise<void>((resolve) => {
              let settled = false
              const done = () => {
                if (settled) return
                settled = true
                stream.off("close", done)
                stream.off("error", done)
                stream.off("finish", done)
                resolve()
              }
              stream.once("close", done)
              stream.once("error", done)
              stream.once("finish", done)
              stream.end(done)
            }),
        ).pipe(Effect.catch(() => Effect.void))
      })

      yield* ctx.metadata({
        metadata: {
          output: "",
        },
      })

      const spawnEffect = Effect.gen(function* () {
        yield* Effect.addFinalizer(closeSink)
        const command = yield* buildCommand(input, instance, sandbox)
        const handle = yield* spawner.spawn(command)

        const reader = yield* Effect.forkScoped(
          Stream.runForEach(Stream.decodeText(handle.all), (chunk) => {
            const size = Buffer.byteLength(chunk, "utf-8")
            list.push({ text: chunk, size })
            used += size
            while (used > keep && list.length > 1) {
              const item = list.shift()
              if (!item) break
              used -= item.size
              cut = true
            }

            last = preview(last + chunk)

            if (file) {
              sink?.write(chunk)
            } else {
              full += chunk
              if (Buffer.byteLength(full, "utf-8") > limits.maxBytes) {
                return trunc.write(full).pipe(
                  Effect.andThen((next) =>
                    Effect.sync(() => {
                      file = next
                      cut = true
                      sink = createWriteStream(next, { flags: "a" })
                      full = ""
                    }),
                  ),
                  Effect.andThen(
                    ctx.metadata({
                      metadata: {
                        output: last,
                      },
                    }),
                  ),
                )
              }
            }

            return ctx.metadata({
              metadata: {
                output: last,
              },
            })
          }),
        )

        const abort = Effect.callback<void>((resume) => {
          if (ctx.abort.aborted) return resume(Effect.void)
          const handler = () => resume(Effect.void)
          ctx.abort.addEventListener("abort", handler, { once: true })
          return Effect.sync(() => ctx.abort.removeEventListener("abort", handler))
        })

        const timeout = Effect.sleep(`${input.timeout + 100} millis`)

        const exit = yield* Effect.raceAll([
          handle.exitCode.pipe(Effect.map((code) => ({ kind: "exit" as const, code }))),
          abort.pipe(Effect.map(() => ({ kind: "abort" as const, code: null }))),
          timeout.pipe(Effect.map(() => ({ kind: "timeout" as const, code: null }))),
        ])

        if (exit.kind === "abort") {
          aborted = true
          yield* handle.kill({ forceKillAfter: "3 seconds" }).pipe(Effect.orDie)
        }
        if (exit.kind === "timeout") {
          expired = true
          yield* handle.kill({ forceKillAfter: "3 seconds" }).pipe(Effect.orDie)
        }
        yield* drainOutput(reader)

        return exit.kind === "exit" ? exit.code : null
      })

      const code: number | null = yield* Effect.scoped(sandbox ? Sandbox.run(sandbox, spawnEffect) : spawnEffect).pipe(
        Effect.orDie,
      )

      const meta: string[] = []
      if (expired) {
        meta.push(
          `shell tool terminated command after exceeding timeout ${input.timeout} ms. If this command is expected to take longer and is not waiting for interactive input, retry with a larger timeout value in milliseconds.`,
        )
      }
      if (aborted) meta.push("User aborted the command")
      const raw = list.map((item) => item.text).join("")
      const end = tail(raw, limits.maxLines, limits.maxBytes)
      if (end.cut) cut = true
      if (!file && end.cut) {
        file = yield* trunc.write(raw)
      }

      let output = end.text
      if (!output) output = "(no output)"

      if (cut && file) {
        output = `...output truncated...\n\nFull output saved to: ${file}\n\n` + output
      }

      if (meta.length > 0) {
        output += "\n\n<shell_metadata>\n" + meta.join("\n") + "\n</shell_metadata>"
      }
      return {
        title: input.command,
        metadata: {
          output: last || preview(output),
          exit: code,
          truncated: cut,
          ...(cut && file ? { outputPath: file } : {}),
        },
        output,
      }
    })

    /**
     * Starts the command as a background job: same permission check (done by the caller), sandbox, environment and
     * secret masking as `run`. Returns at once with the job id.
     */
    const startBackground = Effect.fn("ShellTool.startBackground")(function* (
      input: { shell: string; command: string; cwd: string; env: NodeJS.ProcessEnv },
      ctx: Tool.Context,
      instance: InstanceContext,
    ) {
      const cfg = yield* config.get()
      const settings = cfg.background_shell
      const sandbox = cfg.sandbox?.enabled ? sandboxProfile(instance, cfg.sandbox) : undefined
      const services = yield* Effect.context<never>()
      const launch = (io: BackgroundShell.Io) => {
        const spawnEffect = Effect.gen(function* () {
          const command = yield* buildCommand(input, instance, sandbox)
          const handle = yield* spawner.spawn(command)
          io.setPid(Number(handle.pid))
          const reader = yield* Effect.forkScoped(
            Stream.runForEach(Stream.decodeText(handle.all), (chunk) => Effect.sync(() => io.push(chunk))),
          )
          const abort = Effect.callback<void>((resume) => {
            if (io.signal.aborted) return resume(Effect.void)
            const handler = () => resume(Effect.void)
            io.signal.addEventListener("abort", handler, { once: true })
            return Effect.sync(() => io.signal.removeEventListener("abort", handler))
          })
          const exit = yield* Effect.raceAll([
            handle.exitCode.pipe(Effect.map((code) => ({ aborted: false, code: code as number | null }))),
            abort.pipe(Effect.map(() => ({ aborted: true, code: null as number | null }))),
          ])
          if (exit.aborted) yield* handle.kill({ forceKillAfter: "3 seconds" }).pipe(Effect.orDie)
          yield* drainOutput(reader)
          return exit.code
        })
        return Effect.runPromiseWith(services)(
          Effect.scoped(sandbox ? Sandbox.run(sandbox, spawnEffect) : spawnEffect).pipe(Effect.orDie),
        )
      }
      // Like the audit log itself, only the global config turns the audit lines on.
      const audit = yield* config.getGlobal()
      const job = BackgroundShell.start({
        sessionID: ctx.sessionID,
        command: input.command,
        cwd: input.cwd,
        launch,
        maxJobs: settings?.max_jobs,
        maxMs: settings?.max_minutes === undefined ? undefined : settings.max_minutes * 60_000,
        bufferChars: settings?.buffer_kb === undefined ? undefined : settings.buffer_kb * 1024,
        waitMs: settings?.run_wait_seconds === undefined ? undefined : settings.run_wait_seconds * 1000,
        mask: (text) => Redact.mask(text, cfg.redact),
        onEnd: (ended) => void auditJob("exit", ended, audit),
      })
      yield* Effect.promise(() => auditJob("start", job, audit))
      return {
        title: input.command,
        metadata: { background: true, job: job.id, output: "", exit: null, truncated: false },
        output: `Started background job ${job.id}. Use monitor with this id to read its output or wait for a line or the exit, job_list to see jobs and job_stop to stop it.`,
      }
    })

    return () =>
      Effect.gen(function* () {
        const cfg = yield* config.get()
        const shell = Shell.acceptable(typeof cfg.shell === "string" ? cfg.shell : undefined)
        const name = Shell.name(shell)
        const limits = yield* trunc.limits()
        const prompt = ShellPrompt.render(name, process.platform, limits, defaultTimeoutMs)
        const bg = backgroundShell(flags, cfg)
        const parameters = bg
          ? Schema.Struct({
              ...prompt.parameters.fields,
              background: Schema.optional(Schema.Boolean).annotate({
                description:
                  "Start the command in the background and return a job id at once. Use it for servers, watchers and long builds. Read its output with monitor, list jobs with job_list, stop it with job_stop. Jobs are killed when the session ends.",
              }),
            })
          : prompt.parameters
        yield* Effect.logInfo("shell tool using shell", { shell })

        return {
          description: bg
            ? prompt.description +
              "\n\nBackground jobs: set background to true to start a long-running command without waiting for it. It returns a job id. Follow it with monitor, job_list and job_stop. The timeout does not apply to a background job."
            : prompt.description,
          parameters: parameters as typeof prompt.parameters,
          execute: (params: Parameters & { background?: boolean }, ctx: Tool.Context) =>
            Effect.gen(function* () {
              const instanceCtx = yield* InstanceState.context
              const cwd = params.workdir
                ? yield* resolvePath(params.workdir, instanceCtx.directory, shell)
                : instanceCtx.directory
              if (params.timeout !== undefined && params.timeout < 0) {
                throw new Error(`Invalid timeout value: ${params.timeout}. Timeout must be a positive number.`)
              }
              const timeout = params.timeout ?? defaultTimeoutMs
              const ps = Shell.ps(shell)
              if (params.background === true && !bg) {
                throw new Error('Background shell is off. Turn it on with "background_shell": { "enabled": true } in the config.')
              }
              yield* authorizeCommand(
                {
                  command: params.command,
                  cwd,
                  shell,
                  instance: instanceCtx,
                  background: params.background === true,
                },
                ctx.ask,
              ).pipe(Effect.orDie)

              if (params.background === true) {
                return yield* startBackground(
                  { shell, command: params.command, cwd, env: yield* shellEnv(ctx, cwd) },
                  ctx,
                  instanceCtx,
                )
              }

              return yield* run(
                {
                  shell,
                  command: params.command,
                  cwd,
                  env: yield* shellEnv(ctx, cwd),
                  timeout,
                },
                ctx,
                instanceCtx,
              )
            }).pipe(
              Effect.provideService(ChildProcessSpawner, spawner),
              Effect.provideService(FSUtil.Service, fs),
            ),
        }
      })
  }),
)
