// What the file tools tell the model about language server diagnostics: a block after a write or edit, and a
// background warm-up after a read. Neither can fail the tool it belongs to.
import path from "node:path"
import { Effect } from "effect"
import type { LSP } from "../lsp.js"
import { report } from "./diagnostic.js"

/** Syncs the file and returns the error block to append to the tool output, or "" when there is nothing to report. */
export const feedback = (lsp: LSP.Interface, file: string) =>
  Effect.gen(function* () {
    if (!(yield* lsp.hasClients(file))) return ""
    yield* lsp.touchFile(file, true)
    const diagnostics = yield* lsp.diagnostics(file)
    const block = report(file, diagnostics[path.resolve(file)] ?? [])
    return block ? `\n\nLSP errors detected in this file, please fix:\n${block}` : ""
  })

/** Starts the servers for a file the model just read, without waiting for them. */
export const warm = (lsp: LSP.Interface, file: string) => lsp.touchFile(file, false).pipe(Effect.ignoreCause)
