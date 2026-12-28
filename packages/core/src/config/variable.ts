export * as ConfigVariable from "./variable.js"

import os from "os"
import path from "path"
import { Effect } from "effect"
import { type ParseError, parse } from "jsonc-parser"
import { FSUtil } from "@yukioshi/util/fs-util"

type ParseSource =
  | {
      type: "path"
      path: string
    }
  | {
      type: "virtual"
      source: string
      dir: string
    }

/**
 * A project's own config file. Its {env:} reads wait until the project is trusted, and its {file:} reads
 * must resolve (through symlinks) inside the project root, whatever the trust state.
 */
export type ProjectScope = { root: string; trusted: boolean }

type SubstituteInput = ParseSource & {
  text: string
  env?: Record<string, string | undefined>
  /** Collects the resolved path of every {file:path} the text reads. */
  references?: Set<string>
  project?: ProjectScope
  /** Collects the path of every {file:path} that is missing or unreadable. */
  missing?: Set<string>
}

const replaceEnv = (
  text: string,
  env: Record<string, string | undefined> | undefined,
  escape: boolean,
  project?: ProjectScope,
) =>
  text.replace(/\{env:([^}]+)\}/g, (_, name: string) => {
    // An untrusted repository must not read the user's environment: it could name a provider key.
    const value = project && !project.trusted ? "" : (env?.[name] ?? process.env[name]) || ""
    return escape ? JSON.stringify(value).slice(1, -1) : value
  })

/** Apply {env:VAR} substitutions to JSON/JSONC config text, escaping only when raw values break JSON. */
export function substituteEnv(text: string, env?: Record<string, string | undefined>, project?: ProjectScope): string {
  if (!text.includes("{env:")) return text
  const raw = replaceEnv(text, env, false, project)
  const errors: ParseError[] = []
  parse(raw, errors, { allowTrailingComma: true })
  if (!errors.length) return raw
  return replaceEnv(text, env, true, project)
}

/** Apply {env:VAR} and {file:path} substitutions to config text. */
export const substitute = Effect.fn("ConfigVariable.substitute")(function* (input: SubstituteInput) {
  if (input.project && !input.project.trusted && input.text.includes("{env:")) {
    // The values are blanked, not read, so say why a setting came out empty.
    yield* Effect.logWarning("environment variables in a project config are ignored until the project is trusted", {
      source: input.type === "path" ? input.path : input.source,
    })
  }
  if (!input.text.includes("{file:")) return substituteEnv(input.text, input.env, input.project)
  // Escape only when raw values break the JSON (e.g. Windows paths), so configs that parse today keep their meaning.
  const raw = yield* substituteFiles(input, replaceEnv(input.text, input.env, false, input.project))
  const errors: ParseError[] = []
  if (input.text.includes("{env:")) parse(raw, errors, { allowTrailingComma: true })
  if (!errors.length) return raw
  return yield* substituteFiles(input, replaceEnv(input.text, input.env, true, input.project))
})

/** Resolves a project's {file:} target through symlinks; undefined when it leaves the project root. */
const projectReadPath = Effect.fnUntraced(function* (
  fs: FSUtil.Interface,
  project: ProjectScope,
  target: string,
  token: string,
  configSource: string,
) {
  const root = yield* fs.resolve(project.root)
  const real = yield* fs.resolve(target)
  if (FSUtil.contains(root, real)) return real
  yield* Effect.logWarning("config file reference leaves the project and is ignored", {
    source: configSource,
    reference: token,
    path: target,
  })
  return undefined
})

const substituteFiles = Effect.fnUntraced(function* (input: SubstituteInput, text: string) {
  const fs = yield* FSUtil.Service
  const configDir = input.type === "path" ? path.dirname(input.path) : input.dir
  const configSource = input.type === "path" ? input.path : input.source
  let out = ""
  let cursor = 0

  for (const match of text.matchAll(/\{file:[^}]+\}/g)) {
    const token = match[0]
    const index = match.index
    out += text.slice(cursor, index)

    const lineStart = text.lastIndexOf("\n", index - 1) + 1
    const prefix = text.slice(lineStart, index).trimStart()
    if (prefix.startsWith("//")) {
      out += token
      cursor = index + token.length
      continue
    }

    const filePath = token.slice("{file:".length, -1)
    const expandedPath = filePath.startsWith("~/") ? path.join(os.homedir(), filePath.slice(2)) : filePath
    const resolvedPath = path.resolve(configDir, expandedPath)
    const readPath = input.project
      ? yield* projectReadPath(fs, input.project, resolvedPath, token, configSource)
      : resolvedPath
    // A refused reference substitutes empty and is not watched, the same as a missing file.
    const fileContent =
      readPath === undefined
        ? ""
        : yield* Effect.suspend(() => {
            input.references?.add(readPath)
            // Like a missing {env:VAR}, a missing or unreadable file substitutes empty so one stale secret
            // reference cannot take down every Location that loads this config.
            return fs.readFileString(readPath).pipe(
              Effect.tapError(() => Effect.sync(() => input.missing?.add(readPath))),
              Effect.catch((cause) =>
                Effect.logWarning("config file reference is missing or unreadable", {
                  source: configSource,
                  reference: token,
                  path: readPath,
                  cause,
                }).pipe(Effect.as("")),
              ),
            )
          })

    out += JSON.stringify(fileContent.trim()).slice(1, -1)
    cursor = index + token.length
  }

  return out + text.slice(cursor)
})
