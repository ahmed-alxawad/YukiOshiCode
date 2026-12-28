import { confirm, intro, log, outro, spinner } from "@clack/prompts"
import { Service } from "@yukioshi/client/effect/service"
import { childEnvironment } from "@yukioshi/util/child-env"
import { Global } from "@yukioshi/util/global"
import { Effect, FileSystem, Schedule } from "effect"
import { spawnSync } from "node:child_process"
import path from "node:path"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { RetainedImage } from "../../services/retained-image"
import { Updater } from "../../services/updater"
import { licensePaths } from "../../services/release"
import { handlePromptErrors, prompt, requireInteractive } from "../../ui/prompt"
import { errorMessage } from "../../util/error"

export default Runtime.handler(
  Commands.commands.uninstall,
  Effect.fn("cli.uninstall")(function* (input) {
    intro("Uninstall YukiOshi")
    const fs = yield* FileSystem.FileSystem
    const global = yield* Global.Service
    const updater = yield* Updater.Service
    const method = yield* updater.method()
    // Data, config, and state hold sessions, credentials, settings, and prompt history; uninstall only removes the cache.
    // All channels share the cache. Stop background services before deleting it.
    // Read registrations directly: ServiceConfig.options() can migrate files even during a dry run.
    const services = (yield* fs.exists(global.state))
      ? (yield* fs.readDirectory(global.state)).filter((name) => /^service(?:-.*)?\.json$/.test(name))
      : []
    const shell = method === "curl" ? yield* shellConfigs(global.home) : []

    log.info(`Installation method: ${method ?? "unknown"}`)
    if (input.keepConfig) log.info(`Keeping configuration: ${global.config} (--keep-config)`)
    if (input.keepData) log.info(`Keeping session data: ${global.data} (--keep-data)`)
    log.message("The following global files will be removed (shared by YukiOshi versions and channels):")
    if (yield* fs.exists(global.cache)) log.info(`  Cache: ${global.cache}`)
    // Downloaded parts of the program, not session data: removed with --keep-data too.
    const codeSearch = path.join(global.data, "code-search")
    if (yield* fs.exists(codeSearch)) log.info(`  Code search files: ${codeSearch}`)
    services.forEach((name) =>
      log.info(`  Stop background service and persistent terminals: ${path.join(global.state, name)}`),
    )
    shell.forEach((file) => log.info(`  Shell PATH: ${file}`))
    if (method === "curl") log.info(`  Binary (manual removal): ${process.execPath}`)
    if (!method) log.warn("Could not detect the installation method. Remove the installation manually after cleanup.")

    if (input.dryRun) {
      log.warn("Dry run - no changes made")
      outro("Done")
      return
    }
    if (!input.force) {
      yield* requireInteractive("Use --force to uninstall without an interactive terminal, or --dry-run to preview.")
      const accepted = yield* prompt(() =>
        confirm({ message: "Are you sure you want to uninstall?", initialValue: false }),
      )
      if (!accepted) {
        outro("Cancelled")
        return
      }
    }

    const progress = spinner()
    if (services.length) {
      progress.start("Stopping background services...")
      yield* Effect.forEach(services, (name) =>
        Effect.gen(function* () {
          const options = { file: path.join(global.state, name) }
          yield* ServerConnection.shutdownPersistentPty(options).pipe(Effect.ignore)
          yield* Service.stop(options)
        }),
      ).pipe(
        Effect.tap(() => Effect.sync(() => progress.stop("Background services stopped"))),
        Effect.tapCause(() => Effect.sync(() => progress.stop("Failed to stop background services", 1))),
      )
    }

    // A Windows job that was stopped by force leaves permissions on the project's folders. Only the launcher,
    // which stays with the session data, can take them back, so this is the last sure moment.
    if (process.platform === "win32") yield* sweepSandboxGrants(global.data)

    // Links that keep an older YukiOshi replaceable may still run; move them so the cache can go.
    if (process.platform === "win32") yield* RetainedImage.relocate(global.cache, global.tmp)
    const errors: string[] = []
    progress.start("Removing Cache...")
    yield* fs.remove(global.cache, { recursive: true, force: true }).pipe(
      // Windows reports a terminated service as gone before it releases its file handles,
      // so the first removal can race that teardown.
      Effect.retry({
        while: (error) => process.platform === "win32" && error.reason._tag === "Busy",
        schedule: Schedule.max([Schedule.spaced("250 millis"), Schedule.recurs(40)]),
      }),
      Effect.tap(() => Effect.sync(() => progress.stop("Removed Cache"))),
      Effect.catch((error) =>
        Effect.sync(() => {
          progress.stop("Failed to remove Cache", 1)
          errors.push(`Cache: ${errorMessage(error)}`)
        }),
      ),
    )
    yield* fs
      .remove(codeSearch, { recursive: true, force: true })
      .pipe(Effect.catch((error) => Effect.sync(() => errors.push(`Code search files: ${errorMessage(error)}`))))
    yield* Effect.forEach(shell, (file) =>
      fs.readFileString(file).pipe(
        Effect.flatMap((content) => fs.writeFileString(file, cleanShellConfig(content))),
        Effect.catch((error) => Effect.sync(() => errors.push(`Shell config ${file}: ${errorMessage(error)}`))),
      ),
    )
    if (method === "curl") {
      // The licence files of the install script leave with the binary they belong to.
      const files = [process.execPath]
      for (const file of licensePaths(path.dirname(process.execPath))) if (yield* fs.exists(file)) files.push(file)
      log.message("To finish removing the binary, run:")
      if (process.platform === "win32")
        log.info(`  Remove-Item -LiteralPath ${files.map((file) => `'${file.replaceAll("'", "''")}'`).join(",")}`)
      else log.info(`  rm ${files.map((file) => `'${file.replaceAll("'", "'\\''")}'`).join(" ")}`)
    }
    if (errors.length) yield* Effect.fail(new Error(errors.join("\n")))
    outro("Done")
  }, handlePromptErrors),
)

// The same places as installLauncher (@yukioshi/agents) and windows_state_folder (crates/sandbox).
const sweepSandboxGrants = Effect.fnUntraced(function* (data: string) {
  const fs = yield* FileSystem.FileSystem
  const launcher = path.join(data, "agents", "bin", "yukioshi-sandbox-windows.exe")
  const state = path.join(data, "windows-launch")
  if (!(yield* fs.exists(launcher)) || !(yield* fs.exists(state))) return
  const result = yield* Effect.sync(() => spawnSync(launcher, ["--sweep", state], { encoding: "utf8", windowsHide: true, env: childEnvironment() }))
  // Uninstall goes on: it keeps the records and the launcher, so the sweep can be run again.
  if (result.status !== 0 || result.stderr)
    log.warn(
      `Not every sandbox permission was taken back: ${result.stderr || errorMessage(result.error)}\nRun again: "${launcher}" --sweep "${state}"`,
    )
})

const shellConfigs = Effect.fnUntraced(function* (home: string) {
  const fs = yield* FileSystem.FileSystem
  const bin = path.dirname(process.execPath)
  // Keep the PATH entry while another program in the same directory needs it.
  // The rollback copy left by an upgrade (yukioshi.old, yukioshi.exe.old) belongs to YukiOshi, so it does not count.
  const own = new Set([path.basename(process.execPath), "yukioshi.old", "yukioshi.exe.old"])
  if ((yield* fs.readDirectory(bin)).some((name) => !own.has(name))) return []
  const xdg = process.env.XDG_CONFIG_HOME || path.join(home, ".config")
  const zsh = process.env.ZDOTDIR || home
  const candidates: Record<string, string[]> = {
    fish: [path.join(home, ".config/fish/config.fish"), path.join(xdg, "fish/config.fish")],
    zsh: [
      path.join(zsh, ".zshrc"),
      path.join(zsh, ".zshenv"),
      path.join(xdg, "zsh/.zshrc"),
      path.join(xdg, "zsh/.zshenv"),
    ],
    bash: [
      path.join(home, ".bashrc"),
      path.join(home, ".bash_profile"),
      path.join(home, ".profile"),
      path.join(xdg, "bash/.bashrc"),
      path.join(xdg, "bash/.bash_profile"),
    ],
    ash: [path.join(home, ".ashrc"), path.join(home, ".profile")],
    sh: [path.join(home, ".ashrc"), path.join(home, ".profile")],
  }
  const files = [...new Set(candidates[path.basename(process.env.SHELL || "bash")] ?? candidates.bash)]
  return yield* Effect.filter(files, (file) =>
    fs.readFileString(file).pipe(
      Effect.map((content) => cleanShellConfig(content) !== content),
      Effect.orElseSucceed(() => false),
    ),
  )
})

/** A PATH line that adds YukiOshi, or the legacy OpenCode folder it replaces (bash, zsh, fish). */
export function isYukiOshiPathLine(line: string) {
  const trimmed = line.trim()
  if (!trimmed.includes(".yukioshi") && !trimmed.includes(".opencode")) return false
  return (
    /^(export\s+)?PATH=/.test(trimmed) ||
    /^fish_add_path\b/.test(trimmed) ||
    /^set\s+(-[a-zA-Z]+\s+)*(PATH|fish_user_paths)\b/.test(trimmed)
  )
}

export function cleanShellConfig(content: string) {
  const lines = content.split("\n")
  const entry = isYukiOshiPathLine
  return lines
    .filter((line, index) => !entry(line) && !(line.trim() === "# yukioshi" && entry(lines[index + 1] ?? "")))
    .join("\n")
}
