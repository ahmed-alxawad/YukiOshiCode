import fs from "node:fs/promises"
import path from "node:path"
import { expect, test } from "bun:test"
import { Effect } from "effect"
import { make } from "../src/formatter/builtins"
import { tmpdir } from "./fixture/tmpdir"

type Input = Parameters<typeof make>[0]

// The formatters ask some programs what they are (`air --help`) before any file is formatted. That question already
// runs the program, so it has to wait for the project's trust as well.
async function askAir(bin: string, mayStart: boolean) {
  const asked: string[] = []
  const started: string[] = []
  const formatters = make({
    directory: bin,
    worktree: bin,
    bin,
    fs: {} as Input["fs"],
    npm: {} as Input["npm"],
    processes: {
      run: (command: { command: string }) =>
        Effect.sync(() => {
          started.push(command.command)
          return { exitCode: 0, stdout: Buffer.from("air: an R language formatter\n"), stderr: Buffer.alloc(0) }
        }),
    } as unknown as Input["processes"],
    mayStart: (program) =>
      Effect.sync(() => {
        asked.push(program)
        return mayStart
      }),
  })
  const air = Object.values(formatters).find((formatter) => formatter.name === "air")!
  return { command: await Effect.runPromise(air.enabled), asked, started }
}

test.skipIf(process.platform === "win32")("a formatter that may not start is not even asked what it is", async () => {
  await using tmp = await tmpdir()
  const program = path.join(tmp.path, "air")
  await fs.writeFile(program, "#!/bin/sh\n", { mode: 0o755 })

  const refused = await askAir(tmp.path, false)
  expect(refused).toEqual({ command: false, asked: [program], started: [] })

  const allowed = await askAir(tmp.path, true)
  expect(allowed.started).toEqual([program])
  expect(allowed.command).toEqual([program, "format", "$FILE"])
})
