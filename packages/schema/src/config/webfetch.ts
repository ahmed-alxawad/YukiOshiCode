export * as ConfigWebFetch from "./webfetch.js"

import { Schema } from "effect"
import { optional } from "../schema.js"

export class Info extends Schema.Class<Info>("ConfigWebFetch.Info")({
  allow_private: optional(Schema.Boolean).annotate({
    description: "Allow webfetch and remote MCP requests to private, loopback, and link-local addresses.",
  }),
}) {}
