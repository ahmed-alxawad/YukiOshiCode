export * as ShellPermissions from "./permissions.js"

import { Global } from "@yukioshi/util/global"
import { Effect, Result, Schema } from "effect"
import { FileAccess } from "../file-access.js"
import { Permission } from "../permission.js"
import { PermissionPolicy } from "../permission/policy.js"
import { UnreadableCommand } from "../permission/unreadable-command.js"
import { ShellParse } from "./parse.js"
import { ShellProtected } from "./protected.js"
import { ShellWrappers } from "./wrappers.js"

export class UnverifiableError extends Schema.TaggedError<UnverifiableError>()("ShellPermissions.UnverifiableError", {
  reason: Schema.String,
}) {
  override get message() {
    return `Portable shell scanner cannot analyze command: ${this.reason}. A shell deny rule is configured and the command cannot be checked against it; rewrite it without eval or other dynamic execution.`
  }
}

export const requests = Effect.fnUntraced(function* <E>(
  access: FileAccess.Interface,
  input: {
    readonly command: string
    readonly program: string
    readonly target: FileAccess.Target
    readonly once?: boolean
    /** The agent's and session's policy, read only for a command the scanner can't analyze. */
    readonly policy: Effect.Effect<PermissionPolicy.Policy, E>
  },
) {
  const scanned = yield* Effect.result(
    ShellParse.scan(input.command, input.program, input.target.absolute, {
      // The server's home is where a local `~` points, which a bare `os.homedir()` can miss.
      home: input.target.environment.local ? Global.Path.home : null,
      path: input.target.environment.path,
    }),
  )
  // Protected paths hold whatever the rules say, also for commands the scanner can't analyze.
  const checked = yield* ShellProtected.inspect(access, input)
  if (checked.refusal)
    return yield* new Permission.BlockedError({
      rules: [],
      permission: "shell",
      resources: [input.command],
      reason: checked.refusal,
    })
  // A command that can't be read is never remembered: each run needs a person.
  // So does one that hides what it runs, such as a download run in the same line.
  const forced =
    checked.unreadable || Result.isFailure(scanned) || UnreadableCommand.hiddenCommand(input.command)
      ? { [UnreadableCommand.METADATA_KEY]: true }
      : undefined
  const plain = checked.plain.filter((item) => !/[*?]/.test(item))
  if (Result.isFailure(scanned)) {
    // A deny pattern can't be matched against subcommands the scanner couldn't find.
    if (PermissionPolicy.hasDeny(yield* input.policy, "shell"))
      return yield* new UnverifiableError({ reason: scanned.failure.reason })
    // An unanalyzed command may reach any directory, so only rules allowing every directory settle it, and approval
    // is never saved as a pattern.
    return [
      { action: "external_directory", resources: ["*"], save: undefined },
      {
        action: "shell",
        resources: [input.command, ...checked.plain],
        save: undefined,
        metadata: { reason: scanned.failure.reason, ...forced },
      },
    ]
  }
  const parsed = scanned.success
  // Directory arguments are relative to the command's working directory on the same machine.
  const directories = yield* Effect.forEach(parsed.directories, (directory) =>
    access.resolve({ path: directory, base: input.target, kind: "directory" }),
  )
  const external = FileAccess.externalDirectoryRequest([input.target, ...directories, ...checked.external])
  const resources = [...new Set([...parsed.commands.map((command) => command.resource), ...checked.plain])]
  const command =
    resources.length > 0 || input.once || forced
      ? {
          action: "shell",
          resources: resources.length > 0 ? resources : [input.command],
          // One entry per command, as before; the unwrapped forms are added once.
          save: forced
            ? undefined
            : [...parsed.commands.flatMap(remembered), ...plain.filter((item) => !resourcesOf(parsed).has(item))],
          metadata: forced,
        }
      : undefined
  return [external, command].flatMap((request) =>
    request ? [{ ...request, save: input.once ? undefined : request.save }] : [],
  )
})

const resourcesOf = (parsed: ShellParse.Result) => new Set(parsed.commands.map((command) => command.resource))

// "Always allow `sh -c x`" must not become `sh *`, which would allow any command.
function remembered(command: { readonly resource: string; readonly save: string }) {
  const head = command.save.split(" ")[0]!.replace(/^.*\//, "")
  if (!ShellWrappers.RUNNERS.has(head)) return [command.save]
  return /[*?]/.test(command.resource) ? [] : [command.resource]
}
