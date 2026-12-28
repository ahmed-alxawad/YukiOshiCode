import fsSync from "fs"
import fs from "fs/promises"
import path from "path"
import { describe, expect } from "bun:test"
import { Context, Deferred, Effect, Fiber, Layer } from "effect"
import { Environment } from "@yukioshi/core/environment/index"
import { Environments } from "@yukioshi/core/environments"
import type { FileAccess } from "@yukioshi/core/file-access"
import { FileWrite } from "@yukioshi/core/file-write"
import { Flag } from "@yukioshi/core/flag"
import { Formatter } from "@yukioshi/core/formatter"
import { Location } from "@yukioshi/core/location"
import { Permission } from "@yukioshi/core/permission"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Agent } from "@yukioshi/schema/agent"
import { Session } from "@yukioshi/schema/session"
import { SessionMessage } from "@yukioshi/schema/session-message"
import { Tool } from "@yukioshi/schema/tool"
import { Node } from "@yukioshi/util/effect/app-node"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { type EnvironmentFilesTransform, transformEnvironmentFiles } from "./fixture/environment"
import { location } from "./fixture/location"
import { withTempDir } from "./fixture/tmpdir"
import { it } from "./lib/effect"
import { permissionLayer } from "./lib/permission"

const invocation: FileAccess.Invocation = {
  sessionID: Session.ID.make("ses_file_write_test"),
  agent: Agent.ID.make("build"),
  messageID: SessionMessage.ID.make("msg_file_write_test"),
  id: Tool.CallID.make("call-file-write"),
}

// Reach approval synchronously in the unlocked case, rather than depending on filesystem promise timing.
const synchronousReads: EnvironmentFilesTransform = () => ({
  read: (target, range) =>
    Effect.sync(() => {
      const bytes = fsSync.readFileSync(target)
      const offset = range?.offset ?? 0
      return {
        info: { type: "file" as const, size: bytes.length, mtimeMs: 0 },
        bytes: range ? bytes.subarray(offset, offset + range.length) : bytes,
      }
    }),
})

/** A FileWrite over a host directory, with the permission assert and the file system both injectable. */
const buildFileWrite = (
  directory: string,
  assert: Permission.Interface["assert"],
  transformFiles: EnvironmentFilesTransform = () => ({}),
) =>
  Effect.gen(function* () {
    const memoMap = yield* Layer.makeMemoMap
    const scope = yield* Effect.scope
    return Context.get(
      yield* Layer.buildWithMemoMap(
        LayerNode.compile(FileWrite.node, {
          shared: Node.tags.values.global,
          replacements: [
            Environment.node.replace(transformEnvironmentFiles(transformFiles)),
            Environments.node.mock({}),
            Flag.node.replace(Flag.testLayer()),
            Location.node.replace(
              Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(directory) }))),
            ),
            Permission.node.replace(permissionLayer({ assert })),
            Formatter.node.mock({ file: () => Effect.succeed(false) }),
          ],
        }),
        memoMap,
        scope,
      ),
      FileWrite.Service,
    )
  })

describe("FileWrite", () => {
  it.live("serializes approvals across Locations and releases the lock on interruption", () =>
    withTempDir((tmp) =>
      Effect.scoped(
        Effect.gen(function* () {
          const target = path.join(tmp.path, "shared.txt")
          yield* Effect.promise(() => fs.writeFile(target, "before"))
          const firstApproval = yield* Deferred.make<void>()
          const secondApproval = yield* Deferred.make<void>()
          const assertions: Permission.AssertInput[] = []
          const memoMap = yield* Layer.makeMemoMap
          const scope = yield* Effect.scope
          const buildWrite = (assert: Permission.Interface["assert"], transformFiles?: EnvironmentFilesTransform) =>
            Layer.buildWithMemoMap(
              LayerNode.compile(FileWrite.node, {
                shared: Node.tags.values.global,
                replacements: [
                  Environment.node.replace(transformEnvironmentFiles(transformFiles)),
                  Environments.node.mock({}),
                  Flag.node.replace(Flag.testLayer()),
                  Location.node.replace(
                    Layer.succeed(
                      Location.Service,
                      Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })),
                    ),
                  ),
                  Permission.node.replace(permissionLayer({ assert })),
                  Formatter.node.mock({ file: () => Effect.succeed(false) }),
                ],
              }),
              memoMap,
              scope,
            ).pipe(Effect.map((context) => Context.get(context, FileWrite.Service)))

          const firstWrite = yield* buildWrite((input) =>
            Effect.sync(() => assertions.push(input)).pipe(
              Effect.andThen(Deferred.succeed(firstApproval, undefined)),
              Effect.andThen(Effect.never),
            ),
          )
          const secondWrite = yield* buildWrite(
            (input) =>
              Effect.sync(() => assertions.push(input)).pipe(
                Effect.andThen(Deferred.succeed(secondApproval, undefined)),
              ),
            synchronousReads,
          )
          expect(firstWrite).not.toBe(secondWrite)

          const first = yield* firstWrite.write({ path: "shared.txt", content: "first" }, invocation).pipe(
            Effect.forkScoped,
          )
          yield* Deferred.await(firstApproval)
          const second = yield* secondWrite.write({ path: "shared.txt", content: "second" }, invocation).pipe(
            Effect.forkScoped,
          )
          yield* Effect.yieldNow
          expect(yield* Deferred.isDone(secondApproval)).toBe(false)

          yield* Fiber.interrupt(first)
          yield* Deferred.await(secondApproval)
          yield* Fiber.join(second)
          expect(assertions).toHaveLength(2)
          expect(assertions[1]?.metadata).toMatchObject({
            files: [{ file: "shared.txt", patch: expect.stringMatching(/-before[\s\S]*\+second/) }],
          })
          expect(yield* Effect.promise(() => fs.readFile(target, "utf8"))).toBe("second")
        }),
      ),
    ),
  )

  it.live("refuses to write over an existing file that cannot be read again, and writes nothing", () =>
    withTempDir((tmp) =>
      Effect.scoped(
        Effect.gen(function* () {
          const target = path.join(tmp.path, "locked.txt")
          yield* Effect.promise(() => fs.writeFile(target, "before"))
          let unreadable = false
          const writes: string[] = []
          const flaky: EnvironmentFilesTransform = (files) => ({
            read: (file, range) =>
              unreadable
                ? Effect.fail(new Environment.Failed({ path: file, cause: new Error("sharing violation") }))
                : files.read(file, range),
            write: (file, bytes) => Effect.sync(() => writes.push(file)).pipe(Effect.andThen(files.write(file, bytes))),
          })
          const write = yield* buildFileWrite(
            tmp.path,
            (input) =>
              Effect.sync(() => {
                if (input.action === "edit") unreadable = true
              }),
            flaky,
          )
          const error = yield* write
            .write({ path: "locked.txt", content: "after" }, invocation)
            .pipe(Effect.flip)
          expect(error).toMatchObject({ message: expect.stringContaining("could not be read again") })
          expect(writes).toEqual([])
          expect(yield* Effect.promise(() => fs.readFile(target, "utf8"))).toBe("before")
        }),
      ),
    ),
  )

  it.live("refuses, and does not recreate, a file whose text is gone at the check", () =>
    withTempDir((tmp) =>
      Effect.scoped(
        Effect.gen(function* () {
          const target = path.join(tmp.path, "racing.txt")
          yield* Effect.promise(() => fs.writeFile(target, "before"))
          let gone = false
          const writes: string[] = []
          const racing: EnvironmentFilesTransform = (files) => ({
            read: (file, range) =>
              gone ? Effect.fail(new Environment.NotFound({ path: file })) : files.read(file, range),
            write: (file, bytes) => Effect.sync(() => writes.push(file)).pipe(Effect.andThen(files.write(file, bytes))),
          })
          const write = yield* buildFileWrite(
            tmp.path,
            (input) =>
              Effect.sync(() => {
                if (input.action === "edit") gone = true
              }),
            racing,
          )
          const error = yield* write
            .write({ path: "racing.txt", content: "after" }, invocation)
            .pipe(Effect.flip)
          expect(error).toMatchObject({ message: expect.stringContaining("changed while the question was open") })
          expect(writes).toEqual([])
          expect(yield* Effect.promise(() => fs.readFile(target, "utf8"))).toBe("before")
        }),
      ),
    ),
  )

  it.live("still creates a file that did not exist when shown", () =>
    withTempDir((tmp) =>
      Effect.scoped(
        Effect.gen(function* () {
          const write = yield* buildFileWrite(tmp.path, () => Effect.void)
          yield* write.write({ path: "fresh.txt", content: "after" }, invocation)
          expect(yield* Effect.promise(() => fs.readFile(path.join(tmp.path, "fresh.txt"), "utf8"))).toBe("after")
        }),
      ),
    ),
  )
})
