import { NodeServices } from "@effect/platform-node"
import { Effect } from "effect"
import { Command } from "effect/cli"
import { Commands } from "../../src/commands/commands"
import changelog from "../../src/commands/handlers/changelog"

// Runs the handler alone: it needs no services, and it must not reach the network.
await Effect.runPromise(
  Command.runWith(Commands.commands.changelog.spec.pipe(Command.withHandler(changelog)), { version: "test" })(
    process.argv.slice(2),
  ).pipe(Effect.provide(NodeServices.layer)),
)
