// The reviewer of permission mode `review`: the session's small model reads the user's request and the one action.
export * as PermissionReviewPlugin from "./permission-review.js"

import { define } from "@yukioshi/plugin/effect/plugin"
import { Effect } from "effect"
import { Generate } from "../generate.js"
import { Model } from "../model.js"
import { PermissionReview } from "../permission/review.js"
import * as Redact from "../redact.js"

export const Plugin = define({
  id: "opencode.permission-review",
  effect: Effect.fn(function* (ctx) {
    const generate = yield* Generate.Service
    const models = yield* Model.Service

    yield* ctx.permission.hook("review", (event) =>
      Effect.gen(function* () {
        const long = PermissionReview.tooLong(event)
        if (long) return Object.assign(event, long)

        // A subagent's prompt was written by a model: what the user asked for is in the session at the top.
        let session = yield* ctx.session.get({ sessionID: event.sessionID })
        const seen = new Set([session.id])
        while (session.parentID && !seen.has(session.parentID)) {
          seen.add(session.parentID)
          session = yield* ctx.session.get({ sessionID: session.parentID })
        }
        const messages = yield* ctx.session.context({ sessionID: session.id })
        const asked = messages.findLast((message) => message.type === "user")?.text ?? ""

        const small = session.model && (yield* models.small(session.model.providerID))
        const answer = yield* generate.text({
          prompt: `${PermissionReview.PROMPT}\n\n${Redact.mask(PermissionReview.input(event, asked))}`,
          model: small ? { providerID: small.providerID, id: small.id } : session.model,
        })
        return Object.assign(event, PermissionReview.parse(answer))
      }).pipe(Effect.ignoreCause({ log: true })),
    )
  }),
})
