import { Option, Schema } from "effect"

declare const YUKIOSHI_VERSION: string
declare const YUKIOSHI_CHANNEL: string
declare const YUKIOSHI_ARTIFACT: string
declare const YUKIOSHI_RELEASE_HIGHLIGHTS: string

const version = typeof YUKIOSHI_VERSION === "string" ? YUKIOSHI_VERSION : "local"
const channel = typeof YUKIOSHI_CHANNEL === "string" ? YUKIOSHI_CHANNEL : "local"
const artifact = typeof YUKIOSHI_ARTIFACT === "string" ? YUKIOSHI_ARTIFACT : "cli"
// Stable release builds embed the release notes' Highlights; every other build has none.
const highlights =
  typeof YUKIOSHI_RELEASE_HIGHLIGHTS === "string"
    ? Option.getOrElse(
        Schema.decodeUnknownOption(
          Schema.fromJsonString(Schema.Array(Schema.Struct({ title: Schema.String, body: Schema.String }))),
        )(YUKIOSHI_RELEASE_HIGHLIGHTS),
        () => [],
      )
    : []

export {
  version as YUKIOSHI_VERSION,
  channel as YUKIOSHI_CHANNEL,
  artifact as YUKIOSHI_ARTIFACT,
  highlights as YUKIOSHI_HIGHLIGHTS,
}
export const YUKIOSHI_LOCAL = channel === "local"
