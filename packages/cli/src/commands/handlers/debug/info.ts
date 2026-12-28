import { EOL, arch, platform, release, type } from "node:os"
import { Effect } from "effect"
import { Global } from "@yukioshi/util/global"
import { pureMode } from "@yukioshi/util/pure"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { YUKIOSHI_VERSION } from "../../../version"

export default Runtime.handler(
  Commands.commands.debug.commands.info,
  Effect.fn("cli.debug.info")(function* () {
    const global = yield* Global.Service
    const terminal = [process.env.TERM_PROGRAM, process.env.TERM].filter(Boolean).join(" / ") || "unknown"
    process.stdout.write(`yukioshi version: ${YUKIOSHI_VERSION}${EOL}`)
    process.stdout.write(`os: ${type()} ${release()} ${arch()} (${platform()})${EOL}`)
    process.stdout.write(`terminal: ${terminal}${EOL}`)
    process.stdout.write(`data: ${global.data}${EOL}`)
    process.stdout.write(`config: ${global.config}${EOL}`)
    if (pureMode()) process.stdout.write(`external plugins: disabled (--pure)${EOL}`)
  }),
)
