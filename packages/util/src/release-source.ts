// Where this project's releases are: the updater and the code search download take their files from here.
export const GITHUB_REPOSITORY = "ahmed-alxawad/YukiOshiCode"

let warnedTestUrl = false

/**
 * The test release server URL (YUKIOSHI_TEST_RELEASE_BASE_URL), or undefined. It is honoured only
 * under `bun test` (NODE_ENV=test) or with YUKIOSHI_UNSAFE_DEV_RELEASE_URL=1, and a production build
 * that ignores it says so on stderr once, so a stray variable cannot redirect downloads silently.
 */
export function testReleaseBaseUrl(env: Record<string, string | undefined> = process.env) {
  const url = env.YUKIOSHI_TEST_RELEASE_BASE_URL
  if (!url) return undefined
  if (env.NODE_ENV === "test" || env.YUKIOSHI_UNSAFE_DEV_RELEASE_URL === "1") {
    if (env.NODE_ENV !== "test" && !warnedTestUrl) {
      warnedTestUrl = true
      process.stderr.write(`warning: using ${url} as the release server (YUKIOSHI_UNSAFE_DEV_RELEASE_URL is set)\n`)
    }
    return url
  }
  if (!warnedTestUrl) {
    warnedTestUrl = true
    process.stderr.write("warning: ignoring YUKIOSHI_TEST_RELEASE_BASE_URL; it only works in tests\n")
  }
  return undefined
}

/** Base URL of the GitHub release pages (`<base>/releases/download/v<version>/<asset>`). */
export function releaseBaseUrl() {
  return (testReleaseBaseUrl() || `https://github.com/${GITHUB_REPOSITORY}`).replace(/\/+$/, "")
}
