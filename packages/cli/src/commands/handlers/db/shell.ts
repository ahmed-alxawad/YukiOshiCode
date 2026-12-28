import { programFile } from "@yukioshi/util/path-program"
import { spawn } from "node:child_process"
import { Effect, Option } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { databasePath } from "../../../database-path"
import { childEnvironment } from "@yukioshi/util/child-env"

// Runs the given SQL statement, or opens the database in the sqlite3 program. Only the user's statement writes.
export default Runtime.handler(
  Commands.commands.db,
  Effect.fn("cli.db.shell")(function* (input) {
    const global = yield* Global.Service
    const file = databasePath(global.data)
    const query = Option.getOrUndefined(input.query)
    if (query !== undefined) {
      const output = yield* Effect.promise(() => runStatement(file, query, input.format))
      if ("problem" in output) {
        process.stderr.write(
          `The SQL statement failed: ${output.problem}. Check the statement; \`yukioshi db path\` prints the database file so you can look at the tables with sqlite3.\n`,
        )
        process.exitCode = 1
        return
      }
      process.stdout.write(output.text)
      return
    }
    const started = yield* Effect.promise(
      () =>
        new Promise<boolean>((resolve) => {
          const child = spawn(programFile("sqlite3"), [file], { env: childEnvironment(), stdio: "inherit" })
          child.on("error", () => resolve(false))
          child.on("close", () => resolve(true))
        }),
    )
    if (!started) {
      process.stderr.write(
        `The sqlite3 program is not installed or not on your PATH. Install it, or pass a statement instead: \`yukioshi db "select count(*) from session"\`.\n`,
      )
      process.exitCode = 1
    }
  }),
)

/** The rows of one statement as the text to print: a JSON array, or tab separated with a header line. */
export async function runStatement(file: string, query: string, format: "json" | "tsv") {
  const { Database } = await import("bun:sqlite")
  try {
    const database = new Database(file, { readwrite: true })
    try {
      const rows = database.query(query).all() as Record<string, unknown>[]
      if (format === "json") return { text: JSON.stringify(rows, null, 2) + "\n" }
      if (!rows.length) return { text: "" }
      const keys = Object.keys(rows[0]!)
      return { text: [keys, ...rows.map((row) => keys.map((key) => row[key]))].map((line) => line.join("\t")).join("\n") + "\n" }
    } finally {
      database.close()
    }
  } catch (error) {
    return { problem: error instanceof Error ? error.message : String(error) }
  }
}
