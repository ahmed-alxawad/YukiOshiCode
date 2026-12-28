import { Service } from "@yukioshi/client/effect/service"
import { Effect } from "effect"
import { EOL } from "node:os"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { errorMessage } from "../../util/error"

export interface IndexingStatus {
  readonly state: "disabled" | "standby" | "indexing" | "indexed" | "error"
  readonly message: string
  readonly processedFiles: number
  readonly totalFiles: number
}

const LABEL: Record<IndexingStatus["state"], string> = {
  disabled: "off",
  standby: "not started",
  indexing: "indexing",
  indexed: "ready",
  error: "error",
}

/** One line for the state, and the progress when indexing is running. */
export function format(status: IndexingStatus): string {
  const progress =
    status.state === "indexing" && status.totalFiles > 0
      ? ` ${status.processedFiles}/${status.totalFiles} files`
      : ""
  const hint = status.state === "disabled" ? " (set indexing.enabled to turn it on)" : ""
  return `codebase index: ${LABEL[status.state]}${progress}${hint}${EOL}${status.message ? `  ${status.message}${EOL}` : ""}`
}

const handler = Effect.fn("cli.indexing")(function* (input: Runtime.Input<typeof Commands.commands.indexing>) {
  // Read-only: the status route never starts indexing. With no server running there is no index to report.
  const server = yield* ServerConnection.resolve({ autostart: false }).pipe(
    Effect.catch(() => Effect.succeed(undefined)),
  )
  if (!server) {
    process.stdout.write(`codebase index: no background server is running, so nothing is indexed.${EOL}`)
    return
  }
  const url = new URL("/api/indexing", server.endpoint.url)
  url.searchParams.set("location[directory]", process.cwd())
  const response = yield* Effect.tryPromise({
    try: () => fetch(url, { headers: Service.headers(server.endpoint) }),
    catch: (cause) => cause,
  })
  if (!response.ok) throw new Error(`The server answered ${response.status} for the codebase index.`)
  const body = yield* Effect.tryPromise({
    try: async () => (await response.json()) as { data: IndexingStatus },
    catch: (cause) => cause,
  })
  if (input.format === "json") {
    process.stdout.write(JSON.stringify(body.data, null, 2) + EOL)
    return
  }
  process.stdout.write(format(body.data))
})

export default Runtime.handler(Commands.commands.indexing, (input) =>
  handler(input).pipe(
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  ),
)
