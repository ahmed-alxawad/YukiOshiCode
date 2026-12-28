import { EOL } from "node:os"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { Effect, Option } from "effect"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"

const PERMISSIONS = ["bash", "read", "edit", "glob", "grep", "webfetch", "task", "todowrite", "websearch", "lsp", "skill"]
const namePattern = /^[a-z0-9][a-z0-9_-]{0,63}$/i

// Writes a new agent file that the config loader already scans ({agent,agents}/**/*.md). It never overwrites a file.
export default Runtime.handler(
  Commands.commands.agent.commands.create,
  Effect.fn("cli.agent.create")(function* (input) {
    const name = input.name
    if (!namePattern.test(name)) {
      process.stderr.write(`Agent names use letters, digits, "-" and "_" only: ${name}${EOL}`)
      process.exitCode = 1
      return
    }
    const description = Option.getOrElse(input.description, () => `Agent ${name}`)
    // As in 1.19.6: the listed permissions are allowed, every other one is denied. An empty list allows all.
    const listed = Option.getOrUndefined(input.permissions)
    const allowed = listed ? listed.split(",").map((item) => item.trim()) : PERMISSIONS
    const unknown = allowed.filter((item) => !PERMISSIONS.includes(item))
    if (unknown.length) {
      process.stderr.write(`Unknown permission: ${unknown.join(", ")}. Available: ${PERMISSIONS.join(", ")}${EOL}`)
      process.exitCode = 1
      return
    }
    const denied = PERMISSIONS.filter((item) => !allowed.includes(item))
    const model = Option.getOrUndefined(input.model)
    if (model !== undefined && !/^[^/\s]+\/\S+$/.test(model)) {
      process.stderr.write(`The model must look like "provider/model": ${model}${EOL}`)
      process.exitCode = 1
      return
    }
    const target = Option.getOrUndefined(input.path)
    const root = target ?? (input.project ? path.join(process.cwd(), ".yukioshi") : Global.Path.config)
    const directory = path.join(root, "agents")
    const file = path.join(directory, `${name}.md`)
    const body = [
      "---",
      `description: ${JSON.stringify(description)}`,
      `mode: ${input.mode}`,
      ...(model === undefined ? [] : [`model: ${JSON.stringify(model)}`]),
      ...(denied.length ? ["permission:", ...denied.map((item) => `  ${item}: deny`)] : []),
      "---",
      "",
      `Describe what the ${name} agent does and how it should answer.`,
      "",
    ].join(EOL)
    yield* Effect.promise(() => mkdir(directory, { recursive: true }))
    const written = yield* Effect.promise(() =>
      writeFile(file, body, { flag: "wx" }).then(
        () => true,
        (error: NodeJS.ErrnoException) => {
          if (error.code === "EEXIST") return false
          throw error
        },
      ),
    )
    if (!written) {
      process.stderr.write(`Agent file already exists, not overwritten: ${file}${EOL}`)
      process.exitCode = 1
      return
    }
    process.stdout.write(`Created ${file}${EOL}`)
    if (input.project) process.stdout.write(`Project agents load only in a trusted project (yukioshi trust).${EOL}`)
  }),
)
