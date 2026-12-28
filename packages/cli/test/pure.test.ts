import { expect, test } from "bun:test"
import fs from "node:fs/promises"
import path from "node:path"
import { isolatedEnv } from "./fixture/environment"
import { tmpdir } from "./fixture/tmpdir"

const cli = path.resolve(import.meta.dir, "..")

async function run(root: string, args: string[]) {
  const child = Bun.spawn([process.execPath, "src/index.ts", ...args], {
    cwd: cli,
    env: isolatedEnv(root, { YUKIOSHI_PURE: undefined }),
    stdout: "pipe",
    stderr: "pipe",
  })
  const [stderr, exitCode] = await Promise.all([
    new Response(child.stderr).text(),
    child.exited,
    new Response(child.stdout).text(),
  ])
  return { stderr, exitCode }
}

// A global plugin that leaves a file behind as soon as anything imports it.
async function addPlugin(root: string) {
  const marker = path.join(root, "plugin-was-loaded")
  const directory = path.join(root, "config", "plugins", "marker")
  await fs.mkdir(directory, { recursive: true })
  await fs.writeFile(
    path.join(directory, "index.ts"),
    `await Bun.write(${JSON.stringify(marker)}, "loaded")\nexport default { id: "marker", setup: async () => {} }\n`,
  )
  return () => Bun.file(marker).exists()
}

test("--pure runs a private server without external plugins and leaves a running server alone", async () => {
  await using root = await tmpdir()
  const loaded = await addPlugin(root.path)
  // Stands in for a running background service, which has its plugins loaded already.
  const requests: string[] = []
  await using running = Bun.serve({
    port: 0,
    fetch(request) {
      requests.push(request.url)
      return new Response(undefined, { status: 500 })
    },
  })
  const state = path.join(root.path, "state", "yukioshi")
  await fs.mkdir(state, { recursive: true })
  await Promise.all(
    ["service.json", "service-local.json"].map((file) =>
      fs.writeFile(path.join(state, file), JSON.stringify({ id: "other", url: running.url.toString(), pid: process.pid })),
    ),
  )

  const pure = await run(root.path, ["debug", "agents", "--pure"])
  expect(pure).toMatchObject({ exitCode: 0 })
  expect(requests).toEqual([])
  expect(await loaded()).toBe(false)

  // The same command with plugins does import it, so the check above means something.
  expect(await run(root.path, ["--standalone", "debug", "agents"])).toMatchObject({ exitCode: 0 })
  expect(await loaded()).toBe(true)
}, 90_000)

test("--pure is refused where only an already running server would answer", async () => {
  await using root = await tmpdir()
  for (const args of [
    ["--pure", "--server", "http://127.0.0.1:9", "debug", "agents"],
    ["--pure", "service", "start"],
    ["--pure", "pair"],
  ]) {
    const result = await run(root.path, args)
    expect(result.exitCode).not.toBe(0)
    expect(result.stderr).toContain("--pure cannot be used")
  }
}, 90_000)
