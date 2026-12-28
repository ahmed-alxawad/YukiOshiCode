import { describe, expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import { mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { Effect, Layer } from "effect"
import { Config } from "../../src/config"
import { Location } from "../../src/location"
import { Checkpoint, layer } from "../../src/checkpoint/index"

function git(cwd: string, ...args: string[]) {
  return execFileSync("git", args, { cwd, encoding: "utf8" }).trim()
}

function repository() {
  const directory = mkdtempSync(path.join(tmpdir(), "yukioshi-checkpoint-service-"))
  git(directory, "init", "-q")
  git(directory, "config", "user.name", "Test")
  git(directory, "config", "user.email", "test@example.invalid")
  writeFileSync(path.join(directory, "file.txt"), "one")
  git(directory, "add", ".")
  git(directory, "commit", "-qm", "initial")
  return directory
}

// Config is read only through its document entries; Location only for the directory.
function run<A>(directory: string, settings: Record<string, unknown>, body: Effect.Effect<A, unknown, Checkpoint.Service>) {
  const config = Layer.succeed(Config.Service, {
    entries: () => Effect.succeed([{ type: "document", info: settings }]),
  } as never)
  const location = Layer.succeed(Location.Service, { directory } as never)
  return Effect.runPromise(body.pipe(Effect.provide(layer.pipe(Layer.provide(Layer.mergeAll(config, location))))))
}

describe("checkpoint service", () => {
  test("records nothing while checkpoints are off", async () => {
    const directory = repository()
    const created = await run(
      directory,
      {},
      Effect.gen(function* () {
        const checkpoints = yield* Checkpoint.Service
        yield* checkpoints.begin({ sessionID: "ses_off" })
        return yield* checkpoints.create({ sessionID: "ses_off", prompt: "change" })
      }),
    )
    expect(created).toBeUndefined()
    expect(git(directory, "for-each-ref", "refs/yukioshi")).toBe("")
  })

  test("saves a checkpoint of the turn's changes when enabled", async () => {
    const directory = repository()
    const created = await run(
      directory,
      { checkpoints: { enabled: true } },
      Effect.gen(function* () {
        const checkpoints = yield* Checkpoint.Service
        yield* checkpoints.begin({ sessionID: "ses_on" })
        // The turn's own edit comes after the baseline, as it does in a real turn.
        writeFileSync(path.join(directory, "file.txt"), "two")
        return yield* checkpoints.create({ sessionID: "ses_on", prompt: "change file" })
      }),
    )
    expect(created?.turn).toBe(1)
    expect(git(directory, "rev-parse", "refs/yukioshi/checkpoints/ses_on")).toBe(created!.id)
  })

  test("a failing checkpoint does not fail the turn", async () => {
    const notRepository = mkdtempSync(path.join(tmpdir(), "yukioshi-checkpoint-plain-"))
    const created = await run(
      notRepository,
      { checkpoints: { enabled: true } },
      Effect.gen(function* () {
        const checkpoints = yield* Checkpoint.Service
        return yield* checkpoints.create({ sessionID: "ses_plain", prompt: "change" })
      }),
    )
    expect(created).toBeUndefined()
  })
})
