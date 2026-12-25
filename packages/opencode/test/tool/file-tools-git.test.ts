// The file tools under every sandbox setting: git runs programs named in its config and hooks, so no tool
// writes there, while other writes keep working when the sandbox is only on by default.
import { afterEach, beforeEach, describe, expect } from "bun:test"
import { Cause, Effect, Exit, Layer } from "effect"
import fs from "fs/promises"
import os from "os"
import path from "path"
import { assertSandboxWrite } from "../../src/tool/sandbox-profile"
import { InstanceState } from "@/effect/instance-state"
import { disposeAllInstances, TestInstance } from "../fixture/fixture"
import { testEffect } from "../lib/effect"

const saved = process.env["YUKIOSHI_SANDBOX_DEFAULT"]
beforeEach(() => void delete process.env["YUKIOSHI_SANDBOX_DEFAULT"])
afterEach(async () => {
  if (saved !== undefined) process.env["YUKIOSHI_SANDBOX_DEFAULT"] = saved
  await disposeAllInstances()
})

const it = testEffect(Layer.empty)

const attempt = (file: string, cfg: Parameters<typeof assertSandboxWrite>[2]) =>
  Effect.gen(function* () {
    const instance = yield* InstanceState.context
    const exit = yield* assertSandboxWrite(file, instance, cfg).pipe(Effect.exit)
    return Exit.isSuccess(exit) ? "allowed" : String(Cause.squash(exit.cause))
  })

describe("file tools and git", () => {
  for (const [name, cfg] of [
    ["no setting", undefined],
    ["sandbox off", { enabled: false }],
    ["sandbox required", { enabled: true }],
  ] as const) {
    it.instance(`${name}: config and hooks are refused`, () =>
      Effect.gen(function* () {
        const { directory } = yield* TestInstance
        for (const file of [".git/config", ".git/hooks/pre-commit"])
          expect(yield* attempt(path.join(directory, file), cfg)).toMatch(cfg?.enabled ? /Sandbox denied write access/ : /git runs programs/)
      }),
    )
  }

  it.instance("by default a write outside the project that was approved still works", () =>
    Effect.gen(function* () {
      const outside = path.join(os.homedir(), "yk-approved.txt")
      expect(yield* attempt(outside, undefined)).toBe("allowed")
      yield* Effect.promise(() => fs.rm(outside, { force: true }))
    }),
  )
})
