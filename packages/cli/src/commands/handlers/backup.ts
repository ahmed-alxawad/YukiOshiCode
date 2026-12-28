// `yukioshi backup [--out FILE]`: writes a private archive of settings and the user's own files. Nothing is sent.
import { EOL } from "node:os"
import path from "node:path"
import { Effect, Option } from "effect"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { Global } from "@yukioshi/util/global"
import { collect, defaultBackupFile, encode, writeBackup } from "../../backup/create"
import { oneLine } from "../../support/terminal"
import { errorMessage } from "../../util/error"

export default Runtime.handler(
  Commands.commands.backup,
  Effect.fn("cli.backup")(
    function* (input) {
      const global = yield* Global.Service
      const roots = { config: global.config, data: global.data, state: global.state }
      const now = new Date()
      const file = Option.isSome(input.out) ? path.resolve(input.out.value) : defaultBackupFile(roots, now)
      const { entries, report } = yield* Effect.promise(() => collect(roots))
      yield* Effect.promise(() => writeBackup(file, encode(entries, now)))
      const out = [
        `backup written, private to you: ${oneLine(file)}`,
        `included (${report.included.length}):`,
        ...report.included.map((name) => `  ${oneLine(name)}`),
        `masked: ${report.masked} value(s); left out inside settings: ${report.left} secret-named key(s) (provider keys, MCP env and headers, service env)`,
        ...report.omitted.map((item) => `omitted ${oneLine(item.area)} ${oneLine(item.path)}: ${item.reason}`),
        "always left out: sign-in data and tokens, keys, the service registration and password, sockets, logs, caches, plugins, symlinks, and every other file in the folders",
        `not on the allow list (${report.leftOut.length}): ${report.leftOut.map((item) => oneLine(`${item.area}/${item.name}`)).join(", ") || "none"}`,
      ]
      process.stdout.write(out.join(EOL) + EOL)
    },
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  ),
)
