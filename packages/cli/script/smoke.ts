#!/usr/bin/env bun
// Smoke test of a built binary: `bun script/smoke.ts <path-to-yukioshi>`.
//
// Runs one prompt against a fake model served from this process, in a throwaway home, and uses only Bun's
// built-ins. A build can print its version and still fail to start a session, which is what this catches.
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"

const argument = process.argv[2]
if (!argument) throw new Error("usage: bun script/smoke.ts <path-to-yukioshi>")
const binary = path.resolve(argument)
const answer = "smoke test answer"

const chunk = (delta: object, finish: string | null = null) =>
  `data: ${JSON.stringify({ id: "smoke", object: "chat.completion.chunk", created: 0, model: "test", choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`
const model = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  fetch: () =>
    new Response(`${chunk({ role: "assistant", content: answer })}${chunk({}, "stop")}data: [DONE]\n\n`, {
      headers: { "content-type": "text/event-stream" },
    }),
})

const root = await mkdtemp(path.join(os.tmpdir(), "yukioshi-smoke-"))
const project = path.join(root, "project")
const config = path.join(root, "config", "yukioshi")
const env = {
  ...process.env,
  HOME: root,
  USERPROFILE: root,
  // Pin the scheduler's user home explicitly. Some macOS runtimes do not derive os.homedir() from HOME.
  YUKIOSHI_TEST_HOME: root,
  XDG_CACHE_HOME: path.join(root, "cache"),
  XDG_CONFIG_HOME: path.join(root, "config"),
  XDG_DATA_HOME: path.join(root, "data"),
  XDG_STATE_HOME: path.join(root, "state"),
  YUKIOSHI_DISABLE_MODELS_FETCH: "1",
}

async function run(args: string[]) {
  const child = Bun.spawn([binary, ...args], {
    cwd: project,
    env,
    stdin: "ignore",
    stdout: "pipe",
    stderr: "pipe",
    timeout: 120_000,
  })
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  if (code !== 0) throw new Error(`yukioshi ${args.join(" ")} exited with ${code}\n${stdout}\n${stderr}`)
  console.log(`ok: yukioshi ${args.join(" ")}`)
  return stdout
}

try {
  await mkdir(project, { recursive: true })
  await mkdir(config, { recursive: true })
  await writeFile(
    path.join(config, "opencode.json"),
    JSON.stringify({
      model: "smoke/test",
      provider: {
        smoke: {
          npm: "@ai-sdk/openai-compatible",
          env: [],
          models: { test: { tool_call: true, limit: { context: 100000, output: 10000 } } },
          options: { apiKey: "not-a-secret", baseURL: `http://127.0.0.1:${model.port}/v1` },
        },
      },
    }),
  )
  await run(["--version"])
  await run(["--help"])
  const reply = await run(["run", "say something"])
  if (!reply.includes(answer)) throw new Error(`the model's answer is missing from the output:\n${reply}`)
} finally {
  // The run above started the background service, which would keep the folder busy.
  await run(["service", "stop"]).catch((error) => console.warn(error.message))
  model.stop(true)
  await rm(root, { recursive: true, force: true })
}
