import { describe, expect, test } from "bun:test"
import { Effect } from "effect"
import fs from "fs"
import os from "os"
import path from "path"
import { replaceFile, replaceFileEffect } from "../src/atomic-replace.js"

const errnoError = (code: string) => Object.assign(new Error(`${code}: test`), { code })
// The shape Effect's FileSystem gives a failed rename: the Node errno sits in reason.cause.
const platformError = (code: string) => ({ reason: { _tag: "PermissionDenied", cause: errnoError(code) } })

function tempPair() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "atomic-replace-"))
  const temporary = path.join(dir, "config.json.tmp")
  const target = path.join(dir, "config.json")
  fs.writeFileSync(temporary, "new")
  fs.writeFileSync(target, "old")
  return { dir, temporary, target }
}

const noSleep = async () => {}

describe("replaceFile", () => {
  test("retries EBUSY twice, then the rename lands", async () => {
    const { dir, temporary, target } = tempPair()
    let calls = 0
    await replaceFile(temporary, target, {
      sleep: noSleep,
      rename: async (from, to) => {
        calls++
        if (calls <= 2) throw errnoError("EBUSY")
        fs.renameSync(from, to)
      },
    })
    expect(calls).toBe(3)
    expect(fs.readFileSync(target, "utf8")).toBe("new")
    expect(fs.existsSync(temporary)).toBe(false)
    fs.rmSync(dir, { recursive: true, force: true })
  })

  test("a rename that always fails with EBUSY surfaces the error and removes the temporary file", async () => {
    const { dir, temporary, target } = tempPair()
    let calls = 0
    const started = Date.now()
    const error = await replaceFile(temporary, target, {
      sleep: noSleep,
      rename: async () => {
        calls++
        throw errnoError("EBUSY")
      },
    }).then(
      () => undefined,
      (failure: unknown) => failure,
    )
    expect((error as NodeJS.ErrnoException).code).toBe("EBUSY")
    expect(calls).toBeGreaterThan(1)
    expect(Date.now() - started).toBeLessThan(5000)
    expect(fs.existsSync(temporary)).toBe(false)
    expect(fs.readFileSync(target, "utf8")).toBe("old")
    fs.rmSync(dir, { recursive: true, force: true })
  })

  test("other errors fail at once and remove the temporary file", async () => {
    const { dir, temporary, target } = tempPair()
    let calls = 0
    await expect(
      replaceFile(temporary, target, {
        sleep: noSleep,
        rename: async () => {
          calls++
          throw errnoError("ENOENT")
        },
      }),
    ).rejects.toMatchObject({ code: "ENOENT" })
    expect(calls).toBe(1)
    expect(fs.existsSync(temporary)).toBe(false)
    fs.rmSync(dir, { recursive: true, force: true })
  })
})

describe("replaceFileEffect", () => {
  test("retries EACCES twice, then the rename lands", async () => {
    let calls = 0
    const removed: string[] = []
    await Effect.runPromise(
      replaceFileEffect("a.tmp", "a", {
        rename: (from, to) =>
          Effect.suspend(() => {
            calls++
            return calls <= 2 ? Effect.fail(platformError("EACCES")) : Effect.void
          }).pipe(Effect.tap(() => Effect.sync(() => expect([from, to]).toEqual(["a.tmp", "a"])))),
        remove: (file) => Effect.sync(() => void removed.push(file)),
      }),
    )
    expect(calls).toBe(3)
    expect(removed).toEqual([])
  })

  test("a rename that always fails with EBUSY surfaces the error and removes the temporary file", async () => {
    let calls = 0
    const removed: string[] = []
    const exit = await Effect.runPromiseExit(
      replaceFileEffect("b.tmp", "b", {
        rename: () =>
          Effect.suspend(() => {
            calls++
            return Effect.fail(platformError("EBUSY"))
          }),
        remove: (file) => Effect.sync(() => void removed.push(file)),
      }),
    )
    expect(exit._tag).toBe("Failure")
    expect(calls).toBeGreaterThan(1)
    expect(removed).toEqual(["b.tmp"])
  })

  test("other errors fail at once and remove the temporary file", async () => {
    let calls = 0
    const removed: string[] = []
    const exit = await Effect.runPromiseExit(
      replaceFileEffect("c.tmp", "c", {
        rename: () =>
          Effect.suspend(() => {
            calls++
            return Effect.fail(platformError("ENOENT"))
          }),
        remove: (file) => Effect.sync(() => void removed.push(file)),
      }),
    )
    expect(exit._tag).toBe("Failure")
    expect(calls).toBe(1)
    expect(removed).toEqual(["c.tmp"])
  })
})
