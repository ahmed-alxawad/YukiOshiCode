import { log } from "@clack/prompts"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Global } from "@yukioshi/util/global"
import { Effect, Option } from "effect"
import { Runtime } from "../../framework/runtime"
import { Commands } from "../commands"

const STATUS_TEXT = {
  trusted: "trusted",
  changed: "untrusted: a setting that runs or redirects something changed since it was trusted",
  untrusted: "untrusted",
} as const

export default Runtime.handler(
  Commands.commands.trust,
  Effect.fn("cli.trust")(function* (input) {
    if (input.revoke && input.status)
      return yield* Effect.fail(
        new Error(
          "--revoke and --status cannot be combined. Use `yukioshi trust --status` to check, or `yukioshi trust --revoke` to remove trust.",
        ),
      )
    const directory = Option.getOrElse(input.directory, () => process.cwd())
    const root = yield* Effect.tryPromise({
      try: () => ProjectTrust.resolveRoot(directory),
      catch: () => new Error(`${directory} is not a folder. Pass the project folder, for example \`yukioshi trust .\`.`),
    })
    const state = Global.Path.state
    if (input.status) {
      const status = yield* Effect.promise(() => ProjectTrust.status(root, state))
      log.info(`${root} is ${STATUS_TEXT[status]}`)
      return
    }
    if (input.revoke) {
      yield* Effect.promise(() => ProjectTrust.revoke(root, state))
      log.success(`Removed trust for ${root}`)
      return
    }
    yield* Effect.promise(() => ProjectTrust.grant(root, state))
    log.success(`Trusted ${root}: its hooks, plugins, MCP servers, formatters and LSP servers may now run.`)
  }),
)
