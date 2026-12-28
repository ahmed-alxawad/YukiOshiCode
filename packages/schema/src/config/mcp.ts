export * as ConfigMCP from "./mcp.js"

import { Schema } from "effect"
import { Mcp } from "../mcp.js"
import { optional } from "../schema.js"

export const Timeout = Mcp.TimeoutConfig
export type Timeout = Mcp.TimeoutConfig
export const Local = Mcp.LocalConfig
export type Local = Mcp.LocalConfig
export const OAuth = Mcp.OAuthConfig
export type OAuth = Mcp.OAuthConfig
export const Remote = Mcp.RemoteConfig
export type Remote = Mcp.RemoteConfig
export const Server = Mcp.ServerConfig
export const Protocol = Mcp.Protocol
export type Protocol = Mcp.Protocol

// A switch names a server that another layer defines, with no command: `disabled` turns it off or on again. 0.4.2 wrote
// it as `enabled` on the server's name; the normalizer turns that into this form. Only a legacy entry may use it.
export const Switch = Schema.Struct({
  type: Schema.Undefined.pipe(optional),
  disabled: Schema.Boolean,
}).annotate({ identifier: "McpServerSwitch" })
export type Switch = typeof Switch.Type

export class Info extends Schema.Class<Info>("Config.MCP")({
  timeout: Timeout.pipe(optional),
  servers: Schema.Record(Schema.String, Schema.Union([Server, Switch])).pipe(optional),
}) {}
