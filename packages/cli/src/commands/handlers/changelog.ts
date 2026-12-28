import { Effect, Option } from "effect"
import { Runtime } from "../../framework/runtime"
import { Commands } from "../commands"
import { releaseBaseUrl } from "../../services/release"
import { parseReleaseVersion } from "../../services/updater-action"
import { YUKIOSHI_VERSION } from "../../version"

// Prints where the release notes live. Nothing is fetched: the release page is the changelog, and
// the updater already downloads from the same place.
export default Runtime.handler(
  Commands.commands.changelog,
  Effect.fn("cli.changelog")(function* (input) {
    const requested = Option.getOrUndefined(input.version)
    const version = (requested ?? YUKIOSHI_VERSION).trim().replace(/^v/, "")
    const releases = `${releaseBaseUrl()}/releases`
    if (!parseReleaseVersion(version)) {
      if (requested !== undefined) return yield* Effect.fail(new Error(`Invalid version: ${requested}`))
      // A build from source has no release number, so only the list of releases applies.
    } else console.log(`Release notes for ${version}: ${releases}/tag/v${version}`)
    console.log(`All releases: ${releases}`)
  }),
)
