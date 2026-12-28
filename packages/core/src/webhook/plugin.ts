export * as WebhookPlugin from "./plugin.js"

import { define, type Context } from "@yukioshi/plugin/effect/plugin"
import type { Entry } from "@yukioshi/schema/config"
import { Form } from "@yukioshi/schema/form"
import { Permission } from "@yukioshi/schema/permission"
import { SessionEvent } from "@yukioshi/schema/session-event"
import type { SessionID } from "@yukioshi/schema/session-id"
import { Global } from "@yukioshi/util/global"
import { Effect } from "effect"
import { Bus } from "../bus.js"
import { Config } from "../config.js"
import { ProjectTrust } from "../project/trust.js"
import { HookSources } from "../hooks/sources.js"
import * as Webhook from "./index.js"

/**
 * Signed JSON posts to the user's `webhooks` for finished or failed turns and for permission and question prompts.
 * Only the user's global config and a trusted project's config count, and nothing that waits on delivery.
 */
export const Plugin = define({
  id: "opencode.webhook",
  effect: (ctx: Context) =>
    Effect.gen(function* () {
      const bus = yield* Bus.Service
      const config = yield* Config.Service
      const global = yield* Global.Service
      const directory = ctx.location.directory

      const active = Effect.gen(function* () {
        const entries: readonly Entry[] = yield* config.entries()
        const hasProject = entries.some(
          (entry) =>
            entry.type === "document" && !HookSources.isGlobal(entry, global.config) && entry.info.webhooks?.length,
        )
        const trusted = hasProject
          ? yield* Effect.promise(async () => {
              const root = await ProjectTrust.resolveRoot(directory)
              return (await ProjectTrust.status(root, global.state)) === "trusted"
            }).pipe(Effect.orElseSucceed(() => false))
          : false
        return entries.flatMap((entry) => {
          if (entry.type !== "document") return []
          if (!HookSources.isGlobal(entry, global.config) && !trusted) return []
          return entry.info.webhooks ?? []
        })
      })

      const emit = (event: Webhook.Event, sessionID: string, detail?: Record<string, unknown>) =>
        Effect.gen(function* () {
          const hooks = yield* active
          if (hooks.length === 0) return
          const payload: Webhook.Payload = {
            event,
            time: new Date().toISOString(),
            // Session titles come from user messages, so they stay out of what is sent.
            session: { id: sessionID, title: "YukiOshi session" },
            project: { directory },
            ...(detail ? { detail } : {}),
          }
          for (const hook of hooks) if (Webhook.wants(hook, event)) Webhook.enqueue(hook, payload)
        }).pipe(Effect.catchCause(() => Effect.void))

      // Execution events carry no location: the session says whether the turn ran here.
      const here = <E, R>(sessionID: SessionID, send: Effect.Effect<void, E, R>) =>
        ctx.session.get({ sessionID }).pipe(
          Effect.map((info) => info.location.directory === directory),
          Effect.orElseSucceed(() => false),
          Effect.flatMap((mine) => (mine ? send : Effect.void)),
        )

      const unsubscribe = yield* bus.listen((event) => {
        if (event.type === SessionEvent.Execution.Succeeded.type) {
          const data = event.data as { sessionID: SessionID }
          return here(data.sessionID, emit("turn.finished", data.sessionID))
        }
        if (event.type === SessionEvent.Execution.Failed.type) {
          const data = event.data as { sessionID: SessionID; error?: unknown }
          const detail = { error: Webhook.text(Webhook.errorMessage(data.error)) }
          return here(data.sessionID, emit("turn.failed", data.sessionID, detail))
        }
        if (event.location?.directory !== directory) return Effect.void
        if (event.type === Permission.Event.Asked.type) {
          const data = event.data as { sessionID: string; action: string; resources: string[] }
          return emit("permission.asked", data.sessionID, {
            permission: data.action,
            patterns: data.resources.slice(0, 8).map((item) => Webhook.text(item)),
          })
        }
        if (event.type === Form.Event.Created.type) {
          const data = event.data as { form: { sessionID: string; fields: unknown[] } }
          return emit("question.asked", data.form.sessionID, { count: data.form.fields.length })
        }
        return Effect.void
      })
      yield* Effect.addFinalizer(() => unsubscribe)
    }),
})
