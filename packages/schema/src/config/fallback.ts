export * as ConfigFallback from "./fallback.js"

import { Schema } from "effect"
import { NonNegativeInt, optional } from "../schema.js"

export class Info extends Schema.Class<Info>("Config.Fallback")({
  enabled: Schema.Boolean.pipe(optional).annotate({
    description:
      "Keep a turn going when the model's provider fails (rate limit, overload, server error, billing or sign-in failure): switch to the next model in `models`, and rotate between a provider's `apiKeys`. Off by default.",
  }),
  models: Schema.String.pipe(Schema.Array, optional).annotate({
    description: 'Models to switch to, in order, as "provider/model".',
  }),
  cooldown: NonNegativeInt.pipe(optional).annotate({
    description:
      "Seconds a model that failed over rests: turns in that time start on the fallback that worked instead of failing again first (default 300; 0 tries the model again every turn).",
  }),
  rotate_keys: Schema.Boolean.pipe(optional).annotate({
    description:
      "Rotate between the keys listed in a provider's options.apiKeys when one hits a rate limit, quota, or sign-in error. On by default when fallback is enabled.",
  }),
}) {}
