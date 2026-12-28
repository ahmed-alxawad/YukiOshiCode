import { EOL } from "os"
import { Effect } from "effect"
import { Service } from "@yukioshi/client/effect/service"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServiceConfig } from "../../../services/service-config"
import { ServerConnection } from "../../../services/server-connection"

export default Runtime.handler(
  Commands.commands.service.commands.start,
  Effect.fn("cli.service.start")(function* () {
    yield* ServerConnection.rejectPure
    const transport = yield* Service.ensure(yield* ServiceConfig.options())
    process.stdout.write(transport.url + EOL)
  }),
)
