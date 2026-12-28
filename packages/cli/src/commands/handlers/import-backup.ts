// `yukioshi import-backup FILE [--yes]`: shows what would change, then asks. Nothing is overwritten silently.
import { EOL } from "node:os"
import fs from "node:fs/promises"
import path from "node:path"
import { createInterface } from "node:readline/promises"
import { Effect } from "effect"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { Global } from "@yukioshi/util/global"
import { apply, plan, readArchive, type Prompter } from "../../backup/import"
import { oneLine } from "../../support/terminal"
import { errorMessage } from "../../util/error"

const STATE: Record<string, string> = {
  create: "create",
  same: "same, nothing to do",
  differs: "differs (kept unless you confirm the replacement)",
  rejected: "refused",
}

export default Runtime.handler(
  Commands.commands["import-backup"],
  Effect.fn("cli.import-backup")(
    function* (input) {
      const global = yield* Global.Service
      const roots = { config: global.config, data: global.data, state: global.state }
      const file = path.resolve(input.file)
      const archive = readArchive(yield* Effect.promise(() => fs.readFile(file)))
      const items = yield* Effect.promise(() => plan(archive, roots))
      const lines: string[] = []
      for (const item of archive.rejected) lines.push(`refused ${oneLine(item.area)} ${oneLine(item.path)}: ${item.reason}`)
      for (const item of items) {
        const sensitive = item.sensitive.length ? `; needs your confirmation: ${item.sensitive.map(oneLine).join(", ")}` : ""
        const reason = item.reason ? ` (${item.reason})` : ""
        lines.push(`${STATE[item.state]!.padEnd(10)} ${oneLine(item.area)} ${oneLine(item.path)}${reason}${sensitive}`)
      }
      process.stdout.write(lines.join(EOL) + EOL)

      const pending = items.filter((item) => item.state === "create" || item.state === "differs")
      if (pending.length === 0) {
        process.stdout.write("nothing to create or replace" + EOL)
        return
      }
      const terminal = process.stdin.isTTY === true && process.stdout.isTTY === true
      if (!terminal && !input.yes) {
        process.stdout.write("nothing was written; run again with --yes to create the new files (no terminal: replacements and confirmations are skipped)" + EOL)
        process.exitCode = 1
        return
      }
      const rl = terminal ? createInterface({ input: process.stdin, output: process.stderr }) : undefined
      try {
        const prompt: Prompter = {
          interactive: terminal,
          confirm: async (question) => (rl ? /^y(es)?$/i.test((await rl.question(question)).trim()) : false),
        }
        const proceed = rl && !input.yes ? yield* Effect.promise(() => prompt.confirm(`Create ${pending.length} file(s) and review the rest? [y/N] `)) : true
        if (!proceed) {
          process.stdout.write("cancelled; nothing was written" + EOL)
          return
        }
        const outcomes = yield* Effect.promise(() => apply(archive, items, roots, prompt))
        process.stdout.write(
          outcomes.map((item) => `${item.action.padEnd(8)} ${oneLine(item.area)} ${item.path}${item.note ? ` (${oneLine(item.note)})` : ""}`).join(EOL) + EOL,
        )
      } finally {
        rl?.close()
      }
    },
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  ),
)
