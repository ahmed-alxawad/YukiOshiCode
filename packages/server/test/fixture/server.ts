import { mkdirSync, writeFileSync } from "node:fs"
import path from "node:path"
import { Effect } from "effect"
import { HttpServer } from "effect/http"
import { ServerProcess } from "../../src/process"

export const startServer = Effect.fnUntraced(function* (directory: string) {
  const server = yield* ServerProcess.start<never, never>({
    hostname: "127.0.0.1",
    port: 0,
    password: "secret",
    app: { version: "test-version" },
    database: { path: ":memory:" },
    config: { directory },
    fs: { filewatcher: false },
    models: { fetch: false },
  })
  return {
    base: HttpServer.formatAddress(server.address),
    headers: { authorization: `Basic ${btoa("yukioshi:secret")}` },
  }
})

/**
 * The server `config` option with `value` as the user's own global config file. Inline `content` will not do for
 * flags: it is restricted like the folder it runs in, and a test folder is not a trusted project.
 */
export const userConfig = (directory: string, value: unknown) => {
  mkdirSync(directory, { recursive: true })
  writeFileSync(path.join(directory, "opencode.json"), JSON.stringify(value))
  return { directory, project: false }
}
