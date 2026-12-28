import { Effect, Stream } from "effect"
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http"

export const DOWNLOAD_TIMEOUT_MS = 60_000

/** GitHub serves release files from its own hosts only; a redirect anywhere else is not followed. */
export const isAllowedHost = (url: URL) => {
  if (url.protocol !== "https:") return false
  const host = url.hostname.toLowerCase()
  return ["github.com", "githubusercontent.com"].some((name) => host === name || host.endsWith(`.${name}`))
}

/**
 * Downloads a release file, checking every redirect against the allowed hosts, within a time limit and, when given,
 * a size limit that stops the download as soon as it is passed.
 */
export const download = (
  http: HttpClient.HttpClient,
  source: string,
  options: {
    readonly name: string
    readonly limit?: number
    readonly timeout?: number
    readonly allowed?: (url: URL) => boolean
  },
) =>
  Effect.gen(function* () {
    const allowed = options.allowed ?? isAllowedHost
    let url = new URL(source)
    for (let hop = 0; hop < 5; hop++) {
      if (!allowed(url))
        return yield* Effect.fail(new Error(`${options.name} download redirected to disallowed host: ${url.hostname}`))
      const response = yield* http
        .execute(HttpClientRequest.get(url.toString()))
        .pipe(Effect.provideService(FetchHttpClient.RequestInit, { redirect: "manual" }))
      if (response.status >= 300 && response.status < 400) {
        const location = response.headers["location"]
        if (!location) return yield* Effect.fail(new Error(`${options.name} download redirect missing Location header`))
        url = new URL(location, url)
        continue
      }
      if (response.status < 200 || response.status >= 300)
        return yield* Effect.fail(
          new Error(`failed to download ${options.name} from ${url.origin}: HTTP ${response.status}`),
        )
      const limit = options.limit
      if (limit === undefined) return new Uint8Array(yield* response.arrayBuffer)
      const chunks: Uint8Array[] = []
      let total = 0
      yield* Stream.runForEach(response.stream, (chunk) => {
        total += chunk.byteLength
        if (total > limit) return Effect.fail(new Error(`${options.name} download is larger than expected; refused`))
        chunks.push(chunk)
        return Effect.void
      })
      return new Uint8Array(Buffer.concat(chunks))
    }
    return yield* Effect.fail(new Error(`too many redirects while downloading ${options.name}`))
  }).pipe(
    Effect.timeout(options.timeout ?? DOWNLOAD_TIMEOUT_MS),
    Effect.mapError((cause) => (cause instanceof Error ? cause : new Error(String(cause)))),
  )
