import { YukiOshi } from "@yukioshi/client"
import { Service } from "@yukioshi/client/effect/service"
import { Session } from "@yukioshi/schema/session"
import { fetchWithTimeout } from "@yukioshi/util/fetch-timeout"
import { Effect, Option, Schema } from "effect"
import { EOL } from "node:os"
import path from "node:path"
import { Commands } from "../../commands"
import { Runtime } from "../../../framework/runtime"
import { ServerConnection } from "../../../services/server-connection"
import { importTranscript, toJson } from "./import-transcripts"

// Sharing was retired in 2.x, so a share link cannot be read; it is refused with a clear message.
const shareURL = /^https?:\/\/[^/]+\/share\/[a-zA-Z0-9_-]+(?:[?#].*)?$/

// The configured model ("provider/model" or { providerID, model }) that imported messages carry.
async function configuredModel(client: ReturnType<typeof YukiOshi.make>, directory: string) {
  const entries = await client.config.get({ location: { directory } })
  const model = entries.flatMap((entry) => (entry.type === "document" && entry.info.model ? [entry.info.model] : [])).at(-1)
  if (typeof model === "string") return model
  return model ? `${model.providerID}/${model.model}` : undefined
}

async function readSessionData(input: {
  readonly file: Option.Option<string>
  readonly from: Option.Option<"claude" | "codex">
  readonly directory: Option.Option<string>
}, client: ReturnType<typeof YukiOshi.make>, directory: string) {
  const file = Option.getOrUndefined(input.file)
  const source = Option.getOrUndefined(input.from)
  if (source && file !== undefined)
    throw new Error(
      "Use --from or a file, not both. --from picks the newest conversation in this folder by itself; drop the file name, or drop --from.",
    )
  if (source || file?.endsWith(".jsonl")) {
    const imported = await importTranscript(source ?? "claude", source ? undefined : file, directory, await configuredModel(client, directory))
    return { text: toJson(imported.data), transcript: { source: imported.source, messages: imported.data.messages.length } }
  }
  if (file === undefined) throw new Error("Name something to import: a session .json file (made by `yukioshi export`), a .jsonl conversation, or --from claude or --from codex.")
  if (shareURL.test(file))
    throw new Error(
      `Importing from a share URL is not supported: session sharing was retired. Export the session to a file with \`yukioshi export <sessionID> > session.json\` and import that file.`,
    )
  const text = file.startsWith("http://") || file.startsWith("https://")
    ? await fetchWithTimeout(file).then((response) => {
        if (!response.ok) throw new Error(`Failed to fetch session data: ${response.statusText}`)
        return response.text()
      })
    : await Bun.file(file)
        .text()
        .catch((error: unknown) => {
          throw new Error(
            `Cannot read ${file}: ${error instanceof Error ? error.message : String(error)}. ` +
              "Check the path, or pass --from claude or --from codex to read a transcript.",
          )
        })
  return { text, transcript: undefined }
}

/** The import itself, shared by `session import` and the top-level `import` alias. */
export type ImportInput = {
  readonly file: Option.Option<string>
  readonly from: Option.Option<"claude" | "codex">
  readonly directory: Option.Option<string>
}

export const importSession = Effect.fn("cli.session.import")(function* (input: ImportInput) {
    const directory = path.resolve(Option.getOrElse(input.directory, () => process.cwd()))
    const server = yield* ServerConnection.resolve()
    const client = YukiOshi.make({
      baseUrl: server.endpoint.url,
      headers: Service.headers(server.endpoint),
    })
    const { text, transcript } = yield* Effect.tryPromise({
      try: () => readSessionData(input, client, directory),
      catch: (cause) =>
        new Error(`Failed to read session data: ${cause instanceof Error ? cause.message : String(cause)}`),
    })
    // The server validates the transcript, including exports written by earlier releases.
    const data = yield* Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Json)))(
      text,
    )
    const location = yield* Effect.promise(() =>
      client.location.get({
        location: { directory },
      }),
    )
    const response = yield* Effect.promise(() =>
      fetch(new URL("/api/experimental/session/import", server.endpoint.url), {
        method: "POST",
        headers: { ...Service.headers(server.endpoint), "content-type": "application/json" },
        body: JSON.stringify({
          ...data,
          location: { directory: location.directory },
        }),
      }),
    )
    if (response.status === 409) {
      process.stderr.write(`Session already exists${EOL}`)
      return
    }
    if (!response.ok) {
      // The body says which field is wrong; the status text alone ("Bad Request") says nothing to act on.
      const detail = yield* Effect.promise(() => response.json().then((body) => body?.message, () => undefined))
      yield* Effect.fail(new Error(`Failed to import session: ${detail || response.statusText}`))
    }
    const imported = yield* Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Struct({ data: Session.Info })))(
      yield* Effect.promise(() => response.text()),
    )
    if (transcript) {
      const names = { claude: "Claude Code", codex: "Codex" }
      process.stdout.write(
        `Imported ${transcript.messages} messages from ${names[transcript.source]}. Continue with: yukioshi -s ${imported.data.id}${EOL}`,
      )
      return
    }
    process.stdout.write(`Imported session: ${imported.data.id}${EOL}`)
  })

export default Runtime.handler(Commands.commands.session.commands.import, importSession)
