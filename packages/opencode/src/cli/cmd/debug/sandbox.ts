import { Effect } from "effect"
import { sandboxStatus, startFailure } from "@yukioshi/sandbox"
import { effectCmd } from "../../effect-cmd"
import { InstanceState } from "@/effect/instance-state"
import { sandboxState } from "@/tool/sandbox-profile"
import * as ShellBackend from "@/tool/shell-backend"
import { Shell } from "@yukioshi/core/shell"

/** What happens to a shell command given the platform and whether the sandbox is on for it. */
export function sandboxEffect(available: boolean, enabled: boolean, platform: NodeJS.Platform, notice?: string) {
  if (notice) return notice
  if (enabled && available) return "shell commands run inside the OS sandbox"
  if (enabled) return "shell commands are refused (the sandbox is on but cannot run here)"
  if (platform === "win32") return "shell commands run without an OS sandbox; permission rules and review mode still apply"
  return available
    ? "shell commands run without an OS sandbox (set sandbox.enabled to true to confine them)"
    : "shell commands run without an OS sandbox"
}

/** Looks at the project of the current folder, the way the shell tool does. */
export const sandboxReport = Effect.gen(function* () {
  const { Config } = yield* Effect.promise(() => import("@/config/config"))
  const config = yield* Config.Service
  const global = yield* config.getGlobal()
  const merged = yield* config.get()
  const settings = merged.sandbox
  const shell = Shell.acceptable(typeof merged.shell === "string" ? merged.shell : undefined)
  const remote = typeof global.shell === "object" && ShellBackend.active(global.shell as ShellBackend.Config) !== undefined
  const state = yield* sandboxState(yield* InstanceState.context, settings, remote, shell)
  const status = sandboxStatus()
  const failure = state.kind === "on" ? yield* startFailure(state.profile, undefined, shell) : undefined
  return {
    status,
    state,
    setting: settings?.enabled,
    available: state.kind === "on" ? failure === undefined : status.available,
    failure,
  }
})

export const SandboxCommand = effectCmd({
  command: "sandbox",
  describe: "show whether the OS sandbox can run on this machine, and what that means for shell commands",
  builder: (yargs) =>
    yargs.option("format", { describe: "output format", type: "string", choices: ["text", "json"], default: "text" }),
  handler: Effect.fn("Cli.debug.sandbox")(function* (args) {
    const report = yield* sandboxReport
    const summary = report.failure ? `cannot start: ${report.failure}` : report.status.summary
    const effect = sandboxEffect(
      report.available,
      report.state.kind === "on",
      report.status.platform,
      report.state.kind === "unavailable" ? report.state.notice : undefined,
    )
    const setting = report.setting ?? "not set"
    if (args.format === "json") {
      process.stdout.write(
        JSON.stringify(
          {
            platform: report.status.platform,
            available: report.available,
            enabled: report.state.kind === "on",
            setting,
            status: summary,
            effect,
          },
          null,
          2,
        ) + "\n",
      )
      return
    }
    console.log(`platform: ${report.status.platform}`)
    console.log(`sandbox: ${summary}`)
    console.log(`sandbox.enabled: ${setting}`)
    console.log(`effect: ${effect}`)
  }),
})
