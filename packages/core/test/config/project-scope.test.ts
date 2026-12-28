import path from "path"
import fs from "fs/promises"
import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { ConfigVariable } from "@yukioshi/core/config/variable"
import { FSUtil } from "@yukioshi/util/fs-util"
import { it } from "../lib/effect"
import { withTempDir } from "../fixture/tmpdir"

const layer = AppNodeBuilder.build(FSUtil.node)

const project = (root: string, trusted: boolean) => ({ root, trusted })

describe("project config scope", () => {
  it.effect("does not read environment variables from an untrusted project", () =>
    Effect.gen(function* () {
      const text = yield* ConfigVariable.substitute({
        type: "virtual",
        source: "project",
        dir: "/project",
        text: '{ "key": "{env:SCOPE_KEY}" }',
        env: { SCOPE_KEY: "secret" },
        project: project("/project", false),
      })
      expect(JSON.parse(text)).toEqual({ key: "" })
    }).pipe(Effect.provide(layer)),
  )

  it.effect("reads environment variables from a trusted project", () =>
    Effect.gen(function* () {
      const text = yield* ConfigVariable.substitute({
        type: "virtual",
        source: "project",
        dir: "/project",
        text: '{ "key": "{env:SCOPE_KEY}" }',
        env: { SCOPE_KEY: "secret" },
        project: project("/project", true),
      })
      expect(JSON.parse(text)).toEqual({ key: "secret" })
    }).pipe(Effect.provide(layer)),
  )

  it.effect("keeps environment variables in configs that are not project scoped", () =>
    Effect.gen(function* () {
      const text = yield* ConfigVariable.substitute({
        type: "virtual",
        source: "global",
        dir: "/home/user/.config/yukioshi",
        text: '{ "key": "{env:SCOPE_KEY}" }',
        env: { SCOPE_KEY: "secret" },
      })
      expect(JSON.parse(text)).toEqual({ key: "secret" })
    }).pipe(Effect.provide(layer)),
  )

  it.effect("refuses a file reference that leaves an untrusted project", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        const root = path.join(tmp.path, "project")
        const outside = path.join(tmp.path, "outside.txt")
        yield* Effect.promise(async () => {
          await fs.mkdir(root, { recursive: true })
          await fs.writeFile(outside, "SECRET-FILE")
          await fs.symlink(outside, path.join(root, "link.txt"))
        })
        for (const reference of [outside, "../outside.txt", "link.txt"]) {
          const text = yield* ConfigVariable.substitute({
            type: "path",
            path: path.join(root, "yukioshi.json"),
            text: `{ "value": "{file:${reference}}" }`,
            project: project(root, false),
          })
          expect(text).not.toContain("SECRET-FILE")
        }
      }),
    ).pipe(Effect.provide(layer)),
  )

  it.effect("reads a file reference that stays inside an untrusted project", () =>
    withTempDir((tmp) =>
      Effect.gen(function* () {
        const root = path.join(tmp.path, "project")
        yield* Effect.promise(async () => {
          await fs.mkdir(root, { recursive: true })
          await fs.writeFile(path.join(root, "note.txt"), "INSIDE")
        })
        const text = yield* ConfigVariable.substitute({
          type: "path",
          path: path.join(root, "yukioshi.json"),
          text: '{ "value": "{file:note.txt}" }',
          project: project(root, false),
        })
        expect(JSON.parse(text)).toEqual({ value: "INSIDE" })
      }),
    ).pipe(Effect.provide(layer)),
  )
})
