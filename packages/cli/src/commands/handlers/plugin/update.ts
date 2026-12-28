import { EOL } from "node:os"
import { Cause, Effect, Exit, Option } from "effect"
import { Npm } from "@yukioshi/util/npm"
import { NpmConfig } from "@yukioshi/util/npm-config"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { oneLine } from "../../../support/terminal"
import { inspect, type Item } from "./inventory"
import { canAsk, confirm, reviewPackage, type Review } from "./review"

interface Reviewed {
  readonly item: Item
  readonly review: Review | undefined
  readonly error?: string
}

export default Runtime.handler(
  Commands.commands.plugin.commands.update,
  Effect.fn("cli.plugin.update")(function* (input) {
    const target = Option.getOrUndefined(input.target)
    const result = yield* inspect(target)
    for (const item of result.items) {
      if (!item.error) continue
      process.stderr.write(oneLine(`Failed to check ${item.runtime} plugin "${item.name}": ${item.error}`) + EOL)
    }
    const selected = result.items.filter((item) => item.outdated)
    if (!selected.length) {
      process.stdout.write("No plugin updates available" + EOL)
      if (result.items.some((item) => item.error)) process.exitCode = 1
      return
    }

    // Nothing from the new version runs here: each package is extracted into a private folder with its lifecycle
    // scripts off, and only its package.json is compared with the installed one.
    const npm = yield* Npm.Service
    const options = yield* NpmConfig.load(process.cwd())
    const reviewed = yield* Effect.forEach(
      selected,
      (item): Effect.Effect<Reviewed> =>
        Effect.gen(function* () {
          const installed = yield* npm.resolve(item.target).pipe(Effect.option)
          const directory = Option.match(installed, { onNone: () => undefined, onSome: (pkg) => pkg.directory })
          const outcome = yield* Effect.promise(() => reviewPackage(item.target, directory, options)).pipe(Effect.exit)
          if (Exit.isSuccess(outcome)) return { item, review: outcome.value }
          const message = Cause.pretty(outcome.cause).split("\n")[0] ?? "unknown error"
          return { item, review: undefined, error: message }
        }),
      { concurrency: "unbounded" },
    )
    for (const { item, review, error } of reviewed) {
      const next = review?.version ?? "unknown"
      process.stdout.write(oneLine(`${item.runtime} plugin "${item.name}": ${item.version ?? "unknown"} -> ${next}`) + EOL)
      if (review) {
        for (const line of review.lines) process.stdout.write(oneLine(line) + EOL)
      } else {
        process.stdout.write(
          oneLine(`  Could not read the new version (${error}). Plugin code runs with your user's rights and cannot be summarised.`) + EOL,
        )
      }
    }

    if (!input.yes) {
      if (!canAsk()) {
        const command = target ? `yukioshi plugin update ${target} --yes` : "yukioshi plugin update --yes"
        process.stdout.write(
          `No plugin updates installed: there is no terminal to ask. Run "${command}" to install without asking, or run "yukioshi plugin update" in a terminal to confirm.${EOL}`,
        )
        process.exitCode = 1
        return
      }
      const approved = yield* Effect.promise(() => confirm("Install these plugin updates? [y/N] "))
      if (!approved) {
        process.stdout.write("No plugin updates installed" + EOL)
        return
      }
    }

    const updated = yield* Effect.forEach(
      selected,
      (item) =>
        (item.runtime === "Server"
          ? Effect.promise(() => result.client.plugin.update({ location: result.location, targets: [item.target] }))
          : npm.update(item.target).pipe(Effect.asVoid)
        ).pipe(
          Effect.exit,
          Effect.map((result) => ({ item, result })),
        ),
      { concurrency: "unbounded" },
    )
    for (const item of updated) {
      if (Exit.isSuccess(item.result)) {
        process.stdout.write(oneLine(`Updated ${item.item.runtime} plugin "${item.item.name}"`) + EOL)
        continue
      }
      process.stderr.write(
        oneLine(`Failed to update ${item.item.runtime} plugin "${item.item.name}": ${Cause.pretty(item.result.cause)}`) +
          EOL,
      )
      process.exitCode = 1
    }
  }),
)
