export * as MemoryTools from "./memory.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import type { Context } from "@yukioshi/plugin/effect/plugin"
import { Effect, Schema } from "effect"
import { Config } from "../../config.js"
import { ConfigEntryObserver } from "../../config/plugin/entry-observer.js"
import { Memory } from "../../memory/index.js"
import { MemoryScan } from "../../memory/scan.js"
import { MemorySettings } from "../../memory/settings.js"
import { MemoryStore } from "../../memory/store.js"
import { Permission } from "../../permission.js"
import { Redact } from "../../redact.js"
import { RedactLog } from "../../redact-log.js"
import { Agent } from "../../agent.js"
import { Global } from "@yukioshi/util/global"
import type { Entry } from "@yukioshi/schema/config"

/** Text as it is written to memory: trimmed, with secrets masked so they never reach the memory files or the prompt. */
export const saveText = (text: string, options?: Parameters<typeof Redact.mask>[1]) => Redact.mask(text.trim(), options)

/**
 * What memory_save writes: the text and the optional key, both masked. The key is written into the memory file and
 * the prompt just like the text, so instruction-like text is refused in either.
 */
export function prepareSave(text: string, key: string | undefined, options?: Parameters<typeof Redact.mask>[1]) {
  const cleanText = saveText(text, options)
  const cleanKey = key === undefined ? undefined : saveText(key, options)
  const scan = MemoryScan.check(cleanKey === undefined ? cleanText : `${cleanKey}\n${cleanText}`)
  return { text: cleanText, key: cleanKey, scan }
}

/** The tools are offered only when the user has switched memory on; an agent's own `memory` setting does not turn it on. */
export const offered = (entries: readonly Entry[]) => MemorySettings.settings(entries).enabled

const SAVE_DESCRIPTION =
  "Save or remove durable project memory that should persist across sessions. 'remember' saves a general project fact; 'correct' saves something the user corrected you on (checked first on recall); 'forget' removes an entry by key or a substring match. Keep saved text concise and genuinely durable - not something specific to this one task. Never save passwords, keys, tokens, personal or health details, financial details, or private topics the user did not ask you to keep; save only project facts."

const RECALL_DESCRIPTION =
  "Recall durable project memory saved earlier with memory_save: general project facts, environment notes, and corrections. Use 'search' with a topic query, or 'catalog' to list everything stored (optionally filtered). Memory is scoped to this project and persists across sessions."

export const SaveInput = Schema.Struct({
  action: Schema.Literals(["remember", "correct", "forget"]).annotate({
    description: "Memory write action to perform",
  }),
  text: Schema.optionalKey(Schema.String.check(Schema.isMaxLength(MemoryStore.ENTRY_MAX))).annotate({
    description: `Memory text to save for remember/correct: a sentence or two, at most ${MemoryStore.ENTRY_MAX} characters.`,
  }),
  query: Schema.optionalKey(Schema.String.check(Schema.isMaxLength(2_000))).annotate({
    description: "Key or substring to match for forget",
  }),
  key: Schema.optionalKey(Schema.String.check(Schema.isMaxLength(256))).annotate({
    description: "Optional stable key for remember/correct; auto-generated from the text if omitted",
  }),
})
export type SaveInput = typeof SaveInput.Type

export const RecallInput = Schema.Struct({
  mode: Schema.Literals(["search", "catalog"]).annotate({
    description: "'search' a topic query against stored memory, or 'catalog' to list what's stored",
  }),
  query: Schema.optionalKey(Schema.String.check(Schema.isMaxLength(2_000))).annotate({
    description: "Topic query for search mode; optional substring filter for catalog mode",
  }),
  limit: Schema.optionalKey(Schema.Number).annotate({
    description: "Maximum results for search mode (default 5, max 20)",
  }),
})
export type RecallInput = typeof RecallInput.Type

export const Output = Schema.Struct({ sources: Schema.Array(Schema.String) })
export type Output = typeof Output.Type

type Invocation = Parameters<typeof Permission.invocation>[0]

const entryLines = (entries: ReadonlyArray<{ readonly key: string; readonly text: string }>) =>
  entries.map((entry) => `- ${entry.key} :: ${entry.text}`)

const sourceHeading = (file: string) => {
  if (file === "corrections.md") return "Corrections"
  if (file === "environment.md") return "Environment"
  return "Project"
}

export const Plugin = {
  id: "yukioshi.tool.memory",
  effect: Effect.fn("MemoryTools.Plugin")(function* (ctx: Context) {
    const config = yield* Config.Service
    const memory = yield* Memory.Service
    const permission = yield* Permission.Service
    const agents = yield* Agent.Service
    const global = yield* Global.Service
    const failure = (message: string) => (error: { readonly message: string }) =>
      new ToolFailure({ message: `${message}: ${error.message}`, error })

    // Registered only while memory is on in config; config changes reload the tool list.
    const loaded = yield* ConfigEntryObserver.observe(config, ctx.event, ctx.tool.reload(), offered)

    // An agent with its own memory (agent file `memory`) reads and writes only that agent's folder.
    const rootFor = Effect.fnUntraced(function* (invocation: Invocation) {
      const agent = yield* agents.get(invocation.agent)
      return agent?.memory
        ? yield* memory.agentRoot(ctx.location, agent.memory, agent.id)
        : yield* memory.root(ctx.location)
    })

    const save = Effect.fnUntraced(function* (input: SaveInput, invocation: Invocation) {
      const root = yield* rootFor(invocation)
      yield* permission.assert({
        action: "memory_save",
        resources: [input.action],
        save: [input.action],
        ...Permission.invocation(invocation),
      })
      if (input.action === "forget") {
        const result = yield* memory.forget({ root, query: (input.query ?? input.text ?? "").trim() })
        return {
          output: { sources: result.files },
          content: `removed=${result.removed}\nfiles=${result.files.join(",") || "none"}`,
        }
      }
      const entries = yield* config.entries()
      const prepared = prepareSave(input.text ?? "", input.key, RedactLog.settings(entries, global.config))
      const text = prepared.text
      if (!text) {
        return {
          output: { sources: [] },
          content: `Provide text to ${input.action}.`,
        }
      }
      // Memory is read back into every prompt, so instruction-like text is refused, or saved with a warning.
      const scan = prepared.scan
      if (scan.level === "refuse") {
        return {
          output: { sources: [] },
          content: `Not saved: ${scan.reasons.join("; ")}. Save a plain project fact instead.`,
        }
      }
      const warning = scan.level === "warn" ? `\nwarning=${scan.reasons.join("; ")}` : ""
      const maxChars = MemorySettings.settings(entries).maxChars
      const result =
        input.action === "correct"
          ? yield* memory.correct({ root, text, key: prepared.key, maxChars })
          : yield* memory.remember({ root, text, key: prepared.key, maxChars })
      if (result.full) {
        const catalog = yield* memory.catalog({ root })
        return {
          output: { sources: [] },
          content: [
            `Not saved: memory holds ${result.full.used} of ${result.full.max} characters and this entry does not fit.`,
            "Make room first: forget entries that are no longer true, or save a shorter entry under an existing key to merge several into one. Current entries:",
            ...entryLines(Object.values(catalog.bySource).flatMap((list) => list ?? [])),
          ].join("\n"),
        }
      }
      return {
        output: { sources: [input.action === "correct" ? "corrections.md" : "project.md"] },
        content: `action=${input.action}\nkey=${result.key}\nchanged=${result.changed}${warning}`,
      }
    })

    const recall = Effect.fnUntraced(function* (input: RecallInput, invocation: Invocation) {
      const root = yield* memory.root(ctx.location)
      yield* permission.assert({
        action: "memory_recall",
        resources: [input.mode],
        save: [input.mode],
        ...Permission.invocation(invocation),
      })
      if (input.mode === "catalog") {
        const result = yield* memory.catalog({ root, query: input.query })
        const sources = Object.keys(result.bySource)
        if (result.count === 0) return { output: { sources }, content: "No stored memory entries matched." }
        const lines = Object.entries(result.bySource).flatMap(([file, entries]) => [
          `## ${sourceHeading(file)}`,
          ...entryLines(entries ?? []),
        ])
        return { output: { sources }, content: lines.join("\n") }
      }
      const query = input.query?.trim() ?? ""
      if (!query) return { output: { sources: [] }, content: "Provide a topic query for search mode." }
      const limit = Math.max(1, Math.min(input.limit ?? 5, 20))
      const hits = yield* memory.search({ root, query, limit })
      if (hits.length === 0) return { output: { sources: [] }, content: `No memory matched "${query}".` }
      return {
        output: { sources: [...new Set(hits.map((hit) => hit.source))] },
        content: hits.map((hit) => `[${sourceHeading(hit.source)}] ${hit.key} :: ${hit.text}`).join("\n"),
      }
    })

    yield* ctx.tool
      .transform((editor) => {
        if (!offered(loaded.entries)) return
        editor.add({
          name: "memory_save",
          description: SAVE_DESCRIPTION,
          input: SaveInput,
          output: Output,
          options: { codemode: false },
          execute: (input, context) => save(input, context).pipe(Effect.mapError(failure("Unable to save memory"))),
        })
        editor.add({
          name: "memory_recall",
          description: RECALL_DESCRIPTION,
          input: RecallInput,
          output: Output,
          options: { codemode: false },
          execute: (input, context) => recall(input, context).pipe(Effect.mapError(failure("Unable to recall memory"))),
        })
      })
      .pipe(Effect.orDie)
  }),
}
