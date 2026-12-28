/**
 * Model-facing language server leaf. It asks the project's language servers about one position in a file. It is
 * off unless the `lsp_tool` flag is on, and the servers run only for files inside the project.
 */
export * as LspTool from "./lsp.js"

import type { Context } from "@yukioshi/plugin/effect/plugin"
import { ToolFailure } from "@yukioshi/ai/effect"
import { Effect, Schema } from "effect"
import path from "node:path"
import { Flag } from "../../flag.js"
import { LSP } from "../../lsp.js"
import { fileURI } from "../../lsp/client.js"
import { isFile } from "../../lsp/server.js"

export const name = "lsp"

const operations = [
  "goToDefinition",
  "findReferences",
  "hover",
  "documentSymbol",
  "workspaceSymbol",
  "goToImplementation",
  "prepareCallHierarchy",
  "incomingCalls",
  "outgoingCalls",
] as const

export const Input = Schema.Struct({
  operation: Schema.Literals(operations).annotate({ description: "The language server operation to run" }),
  filePath: Schema.String.annotate({ description: "The absolute or relative path to the file" }),
  line: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)).annotate({
    description: "The line number (1-based, as shown in editors)",
  }),
  character: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)).annotate({
    description: "The character offset (1-based, as shown in editors)",
  }),
  query: Schema.optional(Schema.String).annotate({
    description: "Search query for workspaceSymbol. Empty string requests all symbols.",
  }),
})

export const Output = Schema.String
export type Output = typeof Output.Type

const description =
  "Ask the project's language servers about a symbol: definition, references, hover text, symbols in a file or the workspace, implementations and call hierarchy. Line and character are 1-based, as in an editor. Results are JSON from the server."

// Operations that map one request to one method. The rest are handled in execute.
const METHODS = {
  goToDefinition: "textDocument/definition",
  findReferences: "textDocument/references",
  hover: "textDocument/hover",
  documentSymbol: "textDocument/documentSymbol",
  goToImplementation: "textDocument/implementation",
  prepareCallHierarchy: "textDocument/prepareCallHierarchy",
} as const

export const Plugin = {
  id: "opencode.tool.lsp",
  effect: Effect.fn("LspTool.Plugin")(function* (ctx: Context) {
    if (!(yield* Flag.enabled("lsp_tool"))) return
    // The tool exists only when the settings enable a language server: without one it could only ever fail.
    const lsp = yield* LSP.Service
    if (!(yield* lsp.enabled())) return

    yield* ctx.tool
      .transform((editor) =>
        editor.add({
          name,
          description,
          input: Input,
          output: Output,
          options: { codemode: true, permission: "read" },
          execute: (input) =>
            Effect.gen(function* () {
              const file = path.isAbsolute(input.filePath)
                ? input.filePath
                : path.join(ctx.location.directory, input.filePath)
              if (!isFile(file)) return yield* new ToolFailure({ message: `File not found: ${file}` })
              if (!(yield* lsp.hasClients(file)))
                return yield* new ToolFailure({ message: "No LSP server available for this file type." })

              yield* lsp.touchFile(file, true)
              const position = {
                textDocument: { uri: fileURI(file) },
                position: { line: input.line - 1, character: input.character - 1 },
              }

              let results: unknown[]
              if (input.operation === "workspaceSymbol") {
                results = flatten(yield* lsp.request(file, "workspace/symbol", { query: input.query ?? "" }))
              } else if (input.operation === "findReferences") {
                results = flatten(
                  yield* lsp.request(file, METHODS.findReferences, {
                    ...position,
                    context: { includeDeclaration: true },
                  }),
                )
              } else if (input.operation === "documentSymbol") {
                results = flatten(
                  yield* lsp.request(file, METHODS.documentSymbol, { textDocument: position.textDocument }),
                )
              } else if (input.operation === "incomingCalls" || input.operation === "outgoingCalls") {
                const items = flatten(yield* lsp.request(file, METHODS.prepareCallHierarchy, position))
                results = items.length === 0 ? [] : flatten(
                  yield* lsp.request(
                    file,
                    input.operation === "incomingCalls" ? "callHierarchy/incomingCalls" : "callHierarchy/outgoingCalls",
                    { item: items[0] },
                  ),
                )
              } else {
                results = flatten(yield* lsp.request(file, METHODS[input.operation], position))
              }

              return {
                output:
                  results.length === 0
                    ? `No results found for ${input.operation}`
                    : JSON.stringify(results, null, 2),
              }
            }),
        }),
      )
      .pipe(Effect.orDie)
  }),
}

function flatten(answers: readonly unknown[]): unknown[] {
  return answers.flatMap((answer) => (Array.isArray(answer) ? answer : [answer]))
}
