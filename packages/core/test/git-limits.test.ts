import { describe, expect } from "bun:test"
import { $ } from "bun"
import fs from "fs/promises"
import path from "path"
import { Effect } from "effect"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Git } from "@yukioshi/core/git"
import { AbsolutePath } from "@yukioshi/core/schema"
import { tmpdirScoped } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"

const it = testEffect(LayerNode.compile(Git.node))

async function initRepo(directory: string) {
  await $`git init`.cwd(directory).quiet()
  await $`git config user.email test@yukioshi.test`.cwd(directory).quiet()
  await $`git config user.name Test`.cwd(directory).quiet()
  await $`git commit --allow-empty -m root`.cwd(directory).quiet()
}

describe("Git index lock recovery", () => {
  it.live("removes only an old unheld lock and preserves fresh or held locks", () =>
    Effect.gen(function* () {
      const root = yield* tmpdirScoped()
      yield* Effect.promise(() => initRepo(root.path))
      const git = yield* Git.Service
      const repository = yield* git.repo.discover(AbsolutePath.make(root.path))
      if (!repository) throw new Error("Repository not found")

      const lock = path.join(root.path, ".git", "index.lock")
      const old = new Date(Date.now() - 61_000)
      yield* Effect.promise(async () => {
        await fs.writeFile(lock, "stale")
        await fs.utimes(lock, old, old)
      })
      yield* git.history.head(repository)
      expect(yield* Effect.promise(() => fs.stat(lock).catch(() => undefined))).toBeUndefined()

      yield* Effect.promise(async () => {
        await fs.writeFile(lock, "fresh")
        const now = new Date()
        await fs.utimes(lock, now, now)
      })
      yield* git.history.head(repository)
      expect(yield* Effect.promise(() => fs.readFile(lock, "utf8"))).toBe("fresh")

      // Windows has no tail, and there an open file cannot be renamed, which is what the removal relies on.
      if (process.platform === "win32") return yield* Effect.promise(() => fs.rm(lock))
      const holder = Bun.spawn(["tail", "-f", lock], { stdout: "ignore", stderr: "ignore" })
      yield* Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 50)))
      yield* Effect.promise(async () => fs.utimes(lock, old, old))
      yield* git.history.head(repository)
      expect(yield* Effect.promise(() => fs.readFile(lock, "utf8"))).toBe("fresh")
      holder.kill()
      yield* Effect.promise(() => holder.exited)
      yield* Effect.promise(() => fs.rm(lock, { force: true }))
    }),
    60_000,
  )
})

describe("Git time limit", () => {
  it.live(
    "stops a git command that never answers",
    () =>
      Effect.gen(function* () {
        const root = yield* tmpdirScoped()
        // A server that accepts the connection and never says anything.
        const server = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {}, open() {} } })
        const previous = process.env.YUKIOSHI_GIT_TIMEOUT_MS
        process.env.YUKIOSHI_GIT_TIMEOUT_MS = "1500"
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            server.stop(true)
            if (previous === undefined) delete process.env.YUKIOSHI_GIT_TIMEOUT_MS
            else process.env.YUKIOSHI_GIT_TIMEOUT_MS = previous
          }),
        )
        const git = yield* Git.Service
        const started = Date.now()
        const error = yield* git.repo
          .clone({
            remote: `git://127.0.0.1:${server.port}/never.git`,
            directory: AbsolutePath.make(path.join(root.path, "checkout")),
          })
          .pipe(Effect.flip)
        expect(error.message).toContain("git")
        expect(error.message).toContain("Timed out")
        expect(Date.now() - started).toBeLessThan(30_000)
      }),
    60_000,
  )
})
