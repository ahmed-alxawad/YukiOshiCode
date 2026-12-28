import { Effect, Option } from "effect"
import { Runtime } from "../../framework/runtime"
import { parseServerURL } from "../../services/service-urls"
import { ServerConnection } from "../../services/server-connection"
import { Env } from "../../env"
import { Commands } from "../commands"
import { startMini } from "./mini"
import root from "./default"
import { Service } from "@yukioshi/client/effect/service"
import { YukiOshi } from "@yukioshi/client/promise"
import { resolveSessionTarget } from "../../session-target"
import { errorMessage } from "../../util/error"
import { interactiveProblem } from "../../ui/prompt"

// `attach <url>` is the root command pointed at a server that is already running. -p and -u set the login
// for this process only (Env.setLogin), so the password never reaches a log or a child process's arguments.
export default Runtime.handler(Commands.commands.attach, (input) =>
  Effect.gen(function* () {
    const url = yield* Effect.try({
      try: () => parseServerURL(input.url),
      catch: () => new Error("attach needs an http(s) server URL, for example http://localhost:4096"),
    })
    if (input.fork && !input.continue && Option.isNone(input.session))
      return yield* Effect.fail(new Error("--fork requires --continue or --session"))
    if (!input.mini && (input.noReplay || Option.isSome(input.replayLimit)))
      return yield* Effect.fail(new Error("--no-replay and --replay-limit require --mini"))
    // After the argument checks, and before the fork below, which already talks to the server.
    const terminal = interactiveProblem({ command: "yukioshi attach", stdin: !input.mini })
    if (terminal) {
      process.stderr.write(terminal + "\n")
      process.exitCode = 1
      return
    }
    Env.setLogin({ password: Option.getOrUndefined(input.password), username: Option.getOrUndefined(input.username) })

    let session = input.session
    let continueLast = input.continue
    if (input.fork) {
      // The fork is made on the server first, so the terminal interface opens on the new session.
      const server = yield* ServerConnection.resolve({ server: url })
      const target = yield* Effect.tryPromise({
        try: () =>
          resolveSessionTarget({
            client: YukiOshi.make({ baseUrl: server.endpoint.url, headers: Service.headers(server.endpoint) }),
            location: { directory: process.cwd() },
            continue: input.continue,
            session: Option.getOrUndefined(input.session),
            fork: true,
            prepare: async (next) => ({ model: next.model, agent: next.agent }),
          }),
        catch: (cause) => new Error(errorMessage(cause)),
      })
      if (!target.session) return yield* Effect.fail(new Error("No session to fork"))
      session = Option.some(target.session.id)
      continueLast = false
    }

    if (input.mini) {
      return yield* startMini({
        server: url,
        continue: continueLast,
        session: Option.getOrUndefined(session),
        fork: false,
        replay: input.noReplay ? false : undefined,
        replayLimit: Option.getOrUndefined(input.replayLimit),
        demo: false,
      })
    }
    return yield* root({
      ...input,
      server: Option.some(url),
      directory: input.dir,
      session,
      continue: continueLast,
      prompt: Option.none(),
      worktree: Option.none(),
      model: Option.none(),
      agent: Option.none(),
      mini: false,
      replay: Option.none(),
      replayLimit: Option.none(),
      demo: false,
      verify: false,
      skipVerify: false,
    })
  }),
)
