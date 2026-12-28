export type Policy = "disable" | "notify" | "auto"
export type Action = "none" | "notify" | "auto"

const maximumComponent = "9007199254740991"
const versionPattern =
  /^v?([0-9]+)\.([0-9]+)\.([0-9]+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/

// A major or pre-release version is only announced: installing it is the user's decision.
export function action(current: string, latest: string, policy: Policy): Action {
  if (policy === "disable" || !isNewer(latest, current)) return "none"
  const next = parseReleaseVersion(latest)
  if (next?.prerelease.length || next?.major !== parseReleaseVersion(current)?.major) return "notify"
  return policy
}

/** True when `latest` is a release after `current`. Two pre-releases of one version do not replace each other. */
export function isNewer(latest: string, current: string) {
  const next = parseReleaseVersion(latest)
  const installed = parseReleaseVersion(current)
  if (!next || !installed) return false
  const order = next.core.localeCompare(installed.core, "en", { numeric: true })
  if (order !== 0) return order > 0
  return installed.prerelease.length > 0 && next.prerelease.length === 0
}

export function parseReleaseVersion(input: string) {
  if (input.length > 256) return
  const match = input.trim().match(versionPattern)
  if (!match) return
  if ([match[1], match[2], match[3]].some(invalidComponent)) return
  if (
    match[4]
      ?.split(".")
      .some((identifier) => identifier.length > 1 && identifier.startsWith("0") && /^[0-9]+$/.test(identifier))
  )
    return
  return {
    major: match[1],
    core: `${match[1]}.${match[2]}.${match[3]}`,
    prerelease: match[4]?.split(".") ?? [],
  }
}

function invalidComponent(value: string) {
  if (value.length > 1 && value.startsWith("0")) return true
  if (value.length !== maximumComponent.length) return value.length > maximumComponent.length
  return value > maximumComponent
}
