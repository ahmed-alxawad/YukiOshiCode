import fs from "node:fs/promises"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { expect } from "bun:test"
import { Effect, Schema } from "effect"
import { Config } from "@yukioshi/core/config"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Location } from "@yukioshi/core/location"
import { LSP } from "@yukioshi/core/lsp"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { Document, Info } from "@yukioshi/schema/config"
import { AbsolutePath } from "@yukioshi/schema/schema"
import { Global } from "@yukioshi/util/global"
import { firstSymbolRange } from "../../src/lsp/symbols.js"
import { tmpdir } from "../fixture/tmpdir"
import { it } from "../lib/effect"

const fixture = fileURLToPath(new URL("../fixture/lsp/fake-lsp-server.js", import.meta.url))

// The user's own setting: a server the configuration adds runs only in a trusted project.
const entries = [
  new Document({
    type: "document",
    info: Schema.decodeUnknownSync(Info)({ lsp: { fake: { command: [process.execPath, fixture], extensions: [".fake"] } } }),
  }),
]

// Longer than the time the service reuses a trust answer.
const pastTrustCache = Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 5_200)))

it.live(
  "a running service follows the project's trust and answers the symbol lookup of a #L line",
  () =>
    Effect.gen(function* () {
      const tmp = yield* Effect.acquireDisposable(Effect.promise(() => tmpdir("yukioshi-lsp-trust-")))
      const project = path.join(tmp.path, "project")
      const state = path.join(tmp.path, "state")
      const file = path.join(project, "a.fake")
      yield* Effect.promise(async () => {
        await fs.mkdir(project)
        await fs.mkdir(state)
        await fs.writeFile(file, "one\ntwo\nthree\n")
      })
      const root = yield* Effect.promise(() => ProjectTrust.canonical(project))
      const lookup = Effect.gen(function* () {
        const lsp = yield* LSP.Service
        yield* lsp.touchFile(file, false)
        return yield* lsp.request(file, "textDocument/documentSymbol", {
          textDocument: { uri: pathToFileURL(file).href },
        })
      })

      yield* Effect.gen(function* () {
        expect(yield* lookup).toEqual([])

        yield* Effect.promise(() => ProjectTrust.grant(root, state))
        yield* pastTrustCache
        const answers = yield* lookup
        expect(answers).toHaveLength(1)
        expect(firstSymbolRange(answers[0] as Parameters<typeof firstSymbolRange>[0], 1)).toEqual({ start: 1, end: 3 })

        // The server still runs, but is not used any more.
        yield* Effect.promise(() => ProjectTrust.revoke(root, state))
        yield* pastTrustCache
        expect(yield* lookup).toEqual([])
      }).pipe(
        Effect.provide(
          AppNodeBuilder.build(LSP.node, [
            Config.node.replace(Config.testLayer(entries)),
            Location.node.replace(Location.boundNode({ directory: AbsolutePath.make(project) })),
            Global.node.replace(
              Global.layerWith({
                state,
                data: path.join(tmp.path, "data"),
                config: path.join(tmp.path, "config"),
                bin: path.join(tmp.path, "bin"),
              }),
            ),
          ]),
        ),
      )
    }).pipe(Effect.scoped),
  60_000,
)
