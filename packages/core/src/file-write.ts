export * as FileWrite from "./file-write.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import type { FileDiff } from "@yukioshi/schema/file-diff"
import { ToolFailure } from "@yukioshi/ai/effect"
import { Bom } from "@yukioshi/util/bom"
import { Global } from "@yukioshi/util/global"
import { Context, Effect, Layer } from "effect"
import { Config } from "./config.js"
import { Environment } from "./environment/index.js"
import { GitWriteGuard } from "./git-write-guard.js"
import { FileAccess } from "./file-access.js"
import { FileMutation } from "./file-mutation.js"
import { Formatter } from "./formatter.js"
import { Location } from "./location.js"
import { Permission } from "./permission.js"
import { RedactSession } from "./redact-session.js"
import type { SessionErrors } from "./session/error.js"
import * as ShellSandbox from "./shell-sandbox.js"
import { fileDiff } from "./tool/plugin/file-diff.js"

export interface WriteInput {
  readonly path: string
  readonly content: string
}

export interface Written extends FileMutation.TextWriteResult {
  /** The file text after a formatter ran on it. */
  readonly formatted?: string
}

export interface Interface {
  /** Resolve a file to write and obtain external-directory approval. */
  readonly target: (
    file: string,
    context: FileAccess.Invocation,
  ) => Effect.Effect<
    FileAccess.Target,
    ToolFailure | Environment.Failed | Permission.Error | SessionErrors.NotFoundError
  >
  /**
   * Fails if a file tool may not change this path: a place git runs programs from, or outside the write boundary
   * of a sandbox that is turned on. `authorize` and `target` include it; a tool that asks on its own calls it.
   */
  readonly check: (target: FileAccess.Target) => Effect.Effect<void, ToolFailure>
  /** Request edit approval for a resolved target, showing the change when it is known. */
  readonly authorize: (
    target: FileAccess.Target,
    context: FileAccess.Invocation,
    preview?: FileDiff.Info,
  ) => Effect.Effect<void, ToolFailure | Permission.Error | SessionErrors.NotFoundError>
  /**
   * Fails, writing nothing, when the file is no longer in the state `shown` describes (created, deleted, a
   * different link, or changed text). Call it after approval and directly before each write.
   */
  readonly verify: (
    target: FileAccess.Target,
    shown: FileMutation.State,
  ) => Effect.Effect<void, ToolFailure | Environment.Failed>
  /** Write approved text, keeping an existing UTF-8 BOM, then format the file. */
  readonly commit: (
    target: FileAccess.Target,
    content: string,
  ) => Effect.Effect<Written, Environment.NotFound | Environment.WrongKind | Environment.Failed>
  /** Resolve, approve, write and format a whole file. */
  readonly write: (
    input: WriteInput,
    context: FileAccess.Invocation,
  ) => Effect.Effect<
    Written,
    | ToolFailure
    | Environment.NotFound
    | Environment.WrongKind
    | Environment.Failed
    | Permission.Error
    | SessionErrors.NotFoundError
  >
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/FileWrite") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const access = yield* FileAccess.Service
    const fileMutation = yield* FileMutation.Service
    const formatter = yield* Formatter.Service
    const permission = yield* Permission.Service
    const config = yield* Config.Service
    const location = yield* Location.Service
    const global = yield* Global.Service

    const check = Effect.fn("FileWrite.check")(function* (target: FileAccess.Target) {
      const refused = GitWriteGuard.refusal(target.absolute)
      if (refused) return yield* new ToolFailure({ message: refused })
      // The sandbox confines this server's own processes and files only, as for shell commands.
      if (!target.environment.local) return
      // Read for every write, so a change to the config files applies to the next one.
      const documents = (yield* config.entries()).flatMap((entry) =>
        entry.type === "document" ? [{ path: entry.path, sandbox: entry.info.sandbox }] : [],
      )
      const denied = yield* ShellSandbox.writeRefusal(
        { directory: location.directory, worktree: location.project.directory },
        ShellSandbox.fromDocuments(documents, global.config),
        target.absolute,
      )
      if (denied) return yield* new ToolFailure({ message: denied })
    })

    const target = Effect.fn("FileWrite.target")(function* (file: string, context: FileAccess.Invocation) {
      const target = yield* access.resolve({ path: file, kind: "file" })
      yield* check(target)
      yield* access.authorizeExternal([target], context)
      return target
    })

    const authorize = Effect.fn("FileWrite.authorize")(function* (
      target: FileAccess.Target,
      context: FileAccess.Invocation,
      preview?: FileDiff.Info,
    ) {
      // Checked here too: some callers resolve their target without going through `target`.
      yield* check(target)
      yield* permission.assert({
        action: "edit",
        resources: [target.resource],
        save: [FileAccess.always(target)],
        metadata: preview ? { files: [preview] } : undefined,
        ...Permission.invocation(context),
      })
    })

    const verify = Effect.fn("FileWrite.verify")(function* (target: FileAccess.Target, shown: FileMutation.State) {
      // Without a shown text there is nothing to read again: only the path's own state counts.
      const look = shown.digest === undefined ? FileMutation.entryOf : FileMutation.stateOf
      // A file that exists but cannot be read again (permission, sharing violation, any read error) is not written over.
      const now = yield* look(target.environment.files, target.absolute).pipe(
        Effect.catch((error) =>
          Effect.fail(
            new ToolFailure({
              message: `The file could not be read again before writing, so nothing was written. Path: ${target.resource}`,
              error,
            }),
          ),
        ),
      )
      if (FileMutation.sameState(shown, now)) return
      return yield* new ToolFailure({
        message: `The file changed while the question was open, read it again. Path: ${target.resource}`,
      })
    })

    const commit = Effect.fn("FileWrite.commit")(function* (target: FileAccess.Target, content: string) {
      const written = yield* fileMutation.writeTextPreservingBom({ target, content })
      if (!(yield* formatter.file(target))) return written
      return {
        ...written,
        formatted: yield* FileMutation.syncTextBom(target.environment.files, target.absolute, written.bom),
      } satisfies Written
    })

    const write = Effect.fn("FileWrite.write")(function* (input: WriteInput, context: FileAccess.Invocation) {
      const resolved = yield* target(input.path, context)
      return yield* Effect.gen(function* () {
        const entry = yield* FileMutation.entryOf(resolved.environment.files, resolved.absolute)
        const current = yield* FileMutation.readOptionalText(resolved.environment.files, resolved.absolute)
        const shown: FileMutation.State = { ...entry, digest: current && FileMutation.digestText(current) }
        const redact = RedactSession.settings(yield* config.entries())
        const content = current
          ? yield* Effect.try({
              try: () => RedactSession.restoreEdit(current.text, "", input.content, redact).newString,
              catch: (error) => new ToolFailure({ message: error instanceof Error ? error.message : String(error) }),
            })
          : input.content
        yield* authorize(
          resolved,
          context,
          fileDiff(resolved.resource, current?.text ?? "", Bom.split(content).text, current ? "modified" : "added"),
        )
        yield* verify(resolved, shown)
        return yield* commit(resolved, content)
      }).pipe(fileMutation.withLock([resolved]))
    })

    return Service.of({ target, check, authorize, verify, commit, write })
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [
    Config.node,
    FileAccess.node,
    FileMutation.node,
    Formatter.node,
    Global.node,
    Location.node,
    Permission.node,
  ],
})
