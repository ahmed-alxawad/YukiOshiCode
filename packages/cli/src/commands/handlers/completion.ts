import path from "node:path"
import { Effect } from "effect"
import { Completions } from "effect/cli"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"

const shells = ["bash", "zsh", "fish", "powershell"] as const

// The script is the same one `--completions <shell>` prints; this command only picks the shell from $SHELL when none is named.
export default Runtime.handler(
  Commands.commands.completion,
  Effect.fn("cli.completion")(function* (input) {
    const named = input.shell._tag === "Some" ? input.shell.value : undefined
    const fromEnv = path.basename(process.env.SHELL ?? "").replace(/^pwsh$/, "powershell")
    const shell = named ?? (shells as readonly string[]).find((item) => item === fromEnv) ?? "bash"
    process.stdout.write(
      Completions.generate(
        Commands.name,
        shell as (typeof shells)[number],
        // The root spec alone has no subcommands: the runtime attaches them, so the script needs the whole tree.
        Completions.fromCommand(Runtime.tree(Commands)),
      ),
    )
  }),
)
