export * as ConfigWebhook from "./webhook.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export const Event = Schema.Literals(["turn.finished", "turn.failed", "permission.asked", "question.asked"])
export type Event = typeof Event.Type

export class Info extends Schema.Class<Info>("ConfigWebhook.Info")({
  url: Schema.String.annotate({ description: "Endpoint that receives a signed JSON POST for each selected event." }),
  events: optional(Schema.Array(Event)).annotate({ description: "Events to send. Default: all of them." }),
  secret: optional(Schema.String).annotate({ description: "Key for the X-YukiOshi-Signature HMAC header." }),
  headers: optional(Schema.Record(Schema.String, Schema.String)).annotate({ description: "Extra request headers." }),
}) {}
