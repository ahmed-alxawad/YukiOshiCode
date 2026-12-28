import { describe, expect } from "bun:test"
import { Effect, Ref, Stream } from "effect"
import { Config } from "@yukioshi/core/config"
import { Session } from "@yukioshi/core/session"
import { LoopPlugin } from "@yukioshi/core/plugin/loop"
import { it } from "../lib/effect"
import { host } from "./host"

const sessionID = Session.ID.make("ses_loop_test")

/** Loads the loop plugin and returns its `/loop` command, with the texts it posts and the prompts it sends. */
const load = Effect.fnUntraced(function* () {
  const said = yield* Ref.make<string[]>([])
  const sent = yield* Ref.make<string[]>([])
  let loopCommand: { execute: (input: unknown) => Effect.Effect<void, unknown> } | undefined
  let loopWait: { execute: (input: unknown, context: unknown) => Effect.Effect<unknown> } | undefined
  yield* LoopPlugin.Plugin.effect(
    host({
      tool: {
        reload: () => Effect.void,
        transform: (callback: (editor: never) => void) => {
          callback({
            add: (tool: { name: string }) => {
              if (tool.name === "loop_wait") loopWait = tool as unknown as typeof loopWait
            },
          } as never)
          return Effect.succeed({ dispose: Effect.void })
        },
      } as never,
      command: {
        list: () => Effect.die("unused command.list"),
        reload: () => Effect.die("unused command.reload"),
        transform: (callback) => {
          callback({
            add: (command: { name: string }) => {
              if (command.name === "loop") loopCommand = command as unknown as typeof loopCommand
            },
          } as never)
          return Effect.succeed({ dispose: Effect.void })
        },
      },
      session: {
        synthetic: ((input: { text: string }) => Ref.update(said, (texts) => [...texts, input.text])) as never,
        prompt: ((input: { text: string }) => Ref.update(sent, (texts) => [...texts, input.text])) as never,
        wait: (() => Effect.void) as never,
      } as never,
    }),
  ).pipe(
    Effect.provideService(Config.Service, {
      entries: () => Effect.succeed([]),
      changes: () => Stream.empty,
    } as never),
  )
  if (!loopCommand) return yield* Effect.die("loop plugin registered no command")
  const run = (text: string) =>
    loopCommand!.execute({ sessionID, prompt: { text }, delivery: "queue" }).pipe(Effect.orDie)
  const wait = (input: unknown) => loopWait!.execute(input, { sessionID }).pipe(Effect.orDie)
  return { run, said, sent, wait }
})

describe("loop plugin", () => {
  it.effect("says that no loop is running when asked to stop one that is not", () =>
    Effect.gen(function* () {
      const { run, said } = yield* load()
      yield* run("stop")
      expect(yield* Ref.get(said)).toEqual(["No loop is running."])
    }),
  )

  it.effect("says how to stop it when a loop starts", () =>
    Effect.gen(function* () {
      const { run, said } = yield* load()
      yield* run("5m check the build")
      const [text] = yield* Ref.get(said)
      expect(text).toContain("Looping every 5m: check the build")
      expect(text).toContain("/loop stop")
    }),
  )

  it.effect("reports an interval with no prompt as an error", () =>
    Effect.gen(function* () {
      const { run } = yield* load()
      const exit = yield* run("5m").pipe(Effect.exit)
      expect(exit._tag).toBe("Failure")
    }),
  )

  it.effect("starts a loop without an interval as self-paced", () =>
    Effect.gen(function* () {
      const { run, said } = yield* load()
      yield* run("check the build")
      const [text] = yield* Ref.get(said)
      expect(text).toContain("Looping self-paced: check the build")
    }),
  )

  it.effect("refuses loop_wait outside a self-paced run", () =>
    Effect.gen(function* () {
      const { wait } = yield* load()
      const result = yield* wait({ seconds: 60 })
      expect(result).toEqual({ output: "loop_wait only works inside a self-paced /loop run." })
    }),
  )
})
