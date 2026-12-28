import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { Credential } from "@yukioshi/core/credential"
import { Integration } from "@yukioshi/core/integration"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHost } from "@yukioshi/core/plugin/host"
import { GoogleAIStudioPlugin } from "@yukioshi/core/plugin/provider/google-ai-studio"
import { testEffect } from "../lib/effect"
import { PluginTestLayer } from "../plugin/fixture"

const it = testEffect(PluginTestLayer)

/** Google's model list answers with `status`; nothing leaves the machine. */
const withGoogle = <A, E, R>(status: number, body: Effect.Effect<A, E, R>) =>
  Effect.acquireUseRelease(
    Effect.sync(() => {
      const original = globalThis.fetch
      globalThis.fetch = Object.assign(async () => new Response("{}", { status }), { preconnect: original.preconnect })
      return original
    }),
    () => body,
    (original) => Effect.sync(() => void (globalThis.fetch = original)),
  )

const integrationID = Integration.ID.make("google")

const signIn = Effect.fn(function* (code: string) {
  const integration = yield* Integration.Service
  const attempt = yield* integration.oauth.connect({ integrationID, methodID: Integration.MethodID.make("ai-studio") })
  const exit = yield* integration.oauth
    .complete({ integrationID, attemptID: attempt.attemptID, code })
    .pipe(Effect.exit)
  return { attempt, exit }
})

describe("Google AI Studio sign-in", () => {
  it.effect("shows the link and saves the pasted key, and refuses a key Google rejects", () =>
    Effect.gen(function* () {
      const plugin = yield* Plugin.Service
      yield* GoogleAIStudioPlugin.effect(yield* PluginHost.make(plugin, "test"))
      const credentials = yield* Credential.Service

      const rejected = yield* withGoogle(400, signIn("wrong"))
      expect(rejected.exit._tag).toBe("Failure")
      expect(yield* credentials.list(integrationID)).toEqual([])

      const accepted = yield* withGoogle(200, signIn("  pasted-key  "))
      expect(accepted.attempt.mode).toBe("code")
      expect(accepted.attempt.url).toBe("https://aistudio.google.com/apikey")
      expect(accepted.exit._tag).toBe("Success")
      expect((yield* credentials.list(integrationID)).map((item) => item.value)).toEqual([
        Credential.Key.make({ type: "key", key: "pasted-key" }),
      ])
    }),
  )
})
