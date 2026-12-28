import { Effect, Option } from "effect"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerProcess } from "../../server-process"
import { serveStartError } from "../../util/serve-error"

export default Runtime.handler(
  Commands.commands.serve,
  Effect.fnUntraced(function* (input) {
    if (input.service && input.stdio) return yield* Effect.fail(new Error("--service and --stdio cannot be combined"))
    const hostname = Option.getOrUndefined(input.hostname)
    const port = Option.getOrUndefined(input.port)
    return yield* ServerProcess.run({
      mode: input.service ? "service" : input.stdio ? "stdio" : "default",
      hostname,
      port,
      cors: input.cors.length > 0 ? input.cors : undefined,
      mdns: input.mdns ? { domain: Option.getOrUndefined(input["mdns-domain"]) } : undefined,
    }).pipe(Effect.mapError((error) => serveStartError(error, hostname ?? "127.0.0.1", port)))
  }),
)
