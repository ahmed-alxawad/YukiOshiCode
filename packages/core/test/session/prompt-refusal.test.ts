import { describe, expect } from "bun:test"
import { Session } from "@yukioshi/schema/session"
import { SessionMessage } from "@yukioshi/schema/session-message"
import { Plugin } from "@yukioshi/core/plugin/service"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { SessionPrompt } from "@yukioshi/core/session/prompt"
import { Effect, Exit } from "effect"
import { it } from "../lib/effect"

const sessionID = Session.ID.make("ses_refusal_test")

describe("prompt refusal", () => {
  it.effect("a refused prompt fails before anything is staged, with the hook's reason", () =>
    Effect.gen(function* () {
      const hooks = PluginHooks.Service.of({
        has: () => true,
        register: () => Effect.void,
        trigger: ((_domain: string, _name: string, event: { prompt: unknown; refused?: string }) =>
          Effect.succeed({ ...event, refused: "no secrets in prompts" })) as never,
      } as never)
      const exit = yield* Effect.exit(
        SessionPrompt.prepare({
          session: { id: sessionID, parentID: undefined } as never,
          messageID: SessionMessage.ID.create(),
          input: { text: "my key is abc" },
        }).pipe(
          Effect.provideService(Plugin.Service, { awaitActivation: Effect.void } as never),
          Effect.provideService(PluginHooks.Service, hooks),
          // The refusal comes before the services that stage a prompt, so the test leaves them out.
        ) as Effect.Effect<unknown, unknown>,
      )
      expect(Exit.isFailure(exit)).toBe(true)
      const failure = Exit.isFailure(exit) ? String(exit.cause) : ""
      expect(failure).toContain("PromptRefusedError")
      expect(failure).toContain("no secrets in prompts")
    }),
  )
})
