// Masks secrets in every log line. The logger lives in util, which core imports and not the other way round, so
// core hands the masker to the logger here. The `redact` settings come from the global config only: a project
// config cannot turn log masking off.
export * as RedactLog from "./redact-log.js"

import path from "node:path"
import { Effect } from "effect"
import { define } from "@yukioshi/plugin/effect/plugin"
import type { Entry } from "@yukioshi/schema/config"
import { Global } from "@yukioshi/util/global"
import { Logging } from "@yukioshi/util/observability/logging"
import { Config } from "./config.js"
import { ConfigEntryObserver } from "./config/plugin/entry-observer.js"
import { Redact } from "./redact.js"

type Options = Parameters<typeof Redact.mask>[1]

let current: Options = undefined

export function scrub(line: string, options?: Options) {
  return Redact.scrubKnown(Redact.mask(line, options))
}

// Installed on import, so lines written before the plugin starts are masked with the defaults.
Logging.setLineFilter((line) => scrub(line, current))

/** The `redact` settings of the global config documents, the later ones winning field by field. */
export function settings(entries: readonly Entry[], globalConfigDirectory: string): Options {
  const root = path.resolve(globalConfigDirectory)
  return entries.reduce<Options>((merged, entry) => {
    if (entry.type !== "document" || entry.path === undefined) return merged
    if (path.resolve(path.dirname(entry.path)) !== root || entry.info.redact === undefined) return merged
    return { ...merged, ...entry.info.redact }
  }, undefined)
}

export const Plugin = define({
  id: "yukioshi.redact-log",
  effect: Effect.fn("RedactLog.Plugin")(function* (ctx) {
    const config = yield* Config.Service
    const globalConfig = (yield* Global.Service).config
    const apply = Effect.gen(function* () {
      current = settings(yield* config.entries(), globalConfig)
    })
    yield* apply
    yield* ConfigEntryObserver.observe(config, ctx.event, apply)
  }),
})
