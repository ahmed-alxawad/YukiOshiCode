import { EOL } from "os"
import path from "path"
import { Effect } from "effect"
import { OpenCode } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import type { ConfigSandbox } from "@yukioshi/schema/config/sandbox"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
// The same rules the shell tool applies, from the core package.
import * as ShellSandbox from "../../../../../core/src/shell-sandbox"

type ConfigDocument = {
  readonly type: string
  readonly path?: string
  readonly info?: { readonly sandbox?: ConfigSandbox.Info; readonly shell_options?: { readonly backend?: string } }
}

/** What a shell command does in each state of the sandbox, in words for the user. */
function effectOf(state: ShellSandbox.State) {
  if (state.kind === "on" && state.profile.windows === "appcontainer")
    return "shell commands run inside a Windows AppContainer, which opens only the project, listed folders and system folders"
  if (state.kind === "on" && process.platform === "win32")
    return "shell commands run inside the Windows sandbox, which limits writing only: they can read your files, sign-in data included"
  if (state.kind === "on") return "shell commands run inside the OS sandbox"
  if (state.kind === "off") return "shell commands run without an OS sandbox"
  return state.notice
}

export default Runtime.handler(
  Commands.commands.debug.commands.sandbox,
  Effect.fn("cli.debug.sandbox")(function* (input) {
    const global = yield* Global.Service
    const { endpoint } = yield* ServerConnection.resolve({ autostart: false })
    const client = OpenCode.make({ baseUrl: endpoint.url, headers: Service.headers(endpoint) })
    const entries = yield* Effect.promise(() => client.config.get({ location: { directory: process.cwd() } }))
    const documents = (entries as readonly ConfigDocument[]).flatMap((entry) =>
      entry.type === "document" ? [{ path: entry.path, sandbox: entry.info?.sandbox }] : [],
    )
    const settings = ShellSandbox.fromDocuments(documents, global.config)
    const folder = process.cwd()
    // Only the global config chooses a docker or ssh backend.
    const backend = (entries as readonly ConfigDocument[])
      .filter((entry) => entry.path !== undefined && path.dirname(entry.path) === global.config)
      .findLast((entry) => entry.info?.shell_options?.backend)?.info?.shell_options?.backend
    const remote = backend === "docker" || backend === "ssh"
    const state = yield* ShellSandbox.state({ directory: folder, worktree: folder }, settings, remote)
    const refused = yield* ShellSandbox.commandRefusal(state, backend)
    const effect = refused ? `shell commands are refused: ${refused}` : effectOf(state)
    if (input.format === "json") {
      process.stdout.write(
        JSON.stringify(
          {
            platform: process.platform,
            enabled: settings?.enabled === true,
            status: state.kind,
            state: state.kind,
            effect,
            refused: refused ?? null,
          },
          null,
          2,
        ) + EOL,
      )
      return
    }
    const setting = settings?.enabled === undefined ? "not set" : String(settings.enabled)
    process.stdout.write(`platform: ${process.platform}${EOL}`)
    process.stdout.write(`sandbox.enabled: ${setting}${EOL}`)
    process.stdout.write(`state: ${state.kind}${EOL}`)
    process.stdout.write(`effect: ${effect}${EOL}`)
  }),
)
