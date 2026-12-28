import { NodeServices } from "@effect/platform-node"
import { Database } from "bun:sqlite"
import { expect, test } from "bun:test"
import { Console, Effect, Option, Stdio } from "effect"
import { mkdtemp, readFile, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { ConfigAgentDefinition } from "@yukioshi/core/config/agent-definition"
import { ConfigMarkdown } from "@yukioshi/core/config/markdown"
import { Commands } from "../src/commands/commands"
import { startupProblem } from "../src/commands/handlers/default"
import { ageMilliseconds } from "../src/commands/handlers/checkpoint/prune"
import { runStatement } from "../src/commands/handlers/db/shell"
import { Runtime } from "../src/framework/runtime"

test("the root command takes --model, --agent, --fork and the mini options", async () => {
  const input = await parse(Commands, [
    ...["-m", "demo/model", "--agent", "plan", "--fork", "--continue"],
    ...["--mini", "--no-replay", "--replay-limit", "5"],
  ])
  expect(input).toMatchObject({
    model: Option.some("demo/model"),
    agent: Option.some("plan"),
    fork: true,
    mini: true,
    replay: Option.some(false),
    replayLimit: Option.some(5),
  })
})

test("startup options that need another one are refused", () => {
  const base = { fork: false, continue: false, mini: false, demo: false }
  expect(startupProblem({ ...base, fork: true })).toBe("--fork requires --continue or --session")
  expect(startupProblem({ ...base, fork: true, session: "ses_1" })).toBeUndefined()
  expect(startupProblem({ ...base, replayLimit: 2 })).toBe("--replay-limit requires --mini")
  expect(startupProblem({ ...base, replay: false })).toBe("--no-replay requires --mini")
  expect(startupProblem({ ...base, demo: true, mini: true })).toBeUndefined()
})

test("run, acp, db, plugin add and checkpoint prune take the 1.19.6 options", async () => {
  const commands = Commands.commands
  expect(await parse(commands.run, ["run", "--mini", "--no-replay", "--demo", "hi"])).toMatchObject({
    mini: true,
    replay: Option.some(false),
    demo: true,
  })
  expect(await parse(commands.acp, ["acp", "--cwd", "/tmp"])).toMatchObject({ cwd: Option.some("/tmp") })
  expect(await parse(commands.db, ["db", "select 1", "--format", "json"])).toMatchObject({
    query: Option.some("select 1"),
    format: "json",
  })
  expect(await parse(commands.db.commands.path, ["db", "path"])).toBeDefined()
  expect(await parse(commands.plugin.commands.add, ["plugin", "add", "pkg", "-g", "-f"])).toMatchObject({
    global: true,
    force: true,
  })
  expect(
    await parse(commands.checkpoint.commands.prune, ["checkpoint", "prune", "--older-than", "12h"]),
  ).toMatchObject({ olderThan: Option.some("12h") })
  expect(ageMilliseconds("90m")).toBe(5_400_000)
  expect(ageMilliseconds("soon")).toBeUndefined()
})

test("db runs a statement and prints it as tsv or json", async () => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "db-query-"))
  const file = path.join(directory, "test.db")
  try {
    const database = new Database(file)
    database.run("create table item (id integer, name text)")
    database.run("insert into item values (1, 'one')")
    database.close()
    expect(await runStatement(file, "select * from item", "tsv")).toEqual({ text: "id\tname\n1\tone\n" })
    expect(await runStatement(file, "select id from item", "json")).toEqual({
      text: JSON.stringify([{ id: 1 }], null, 2) + "\n",
    })
    expect(await runStatement(file, "select * from missing", "tsv")).toHaveProperty("problem")
  } finally {
    await rm(directory, { recursive: true, force: true })
  }
})

test("agent create writes --path, --model and --permissions into an agent the loader accepts", async () => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "agent-create-"))
  try {
    const handler = await import("../src/commands/handlers/agent/create")
    await run(Commands.commands.agent.commands.create, handler.default, [
      ...["agent", "create", "reader", "--path", directory, "--model", "demo/model", "--tools", "read,grep"],
    ])
    const markdown = ConfigMarkdown.parseOption(await readFile(path.join(directory, "agents", "reader.md"), "utf8"))!
    expect(markdown.data.model).toBe("demo/model")
    expect(markdown.data.permission).toMatchObject({ bash: "deny", edit: "deny", task: "deny" })
    expect(markdown.data.permission).not.toHaveProperty("read")
    const outcome = ConfigAgentDefinition.fromFields({
      name: "reader",
      data: markdown.data,
      body: markdown.content.trim(),
      claude: false,
    })
    expect(outcome).toMatchObject({ _tag: expect.not.stringMatching("Rejected") })
    if (outcome._tag === "Rejected") return
    expect(outcome.agent.permissions).toContainEqual({ action: "shell", resource: "*", effect: "deny" })
  } finally {
    await rm(directory, { recursive: true, force: true })
  }
})

async function parse(node: { spec: unknown }, args: string[]) {
  let parsed: unknown
  await run(node, (input: unknown) => Effect.sync(() => void (parsed = input)), args)
  return parsed
}

async function run(node: { spec: unknown }, handler: unknown, args: string[]) {
  await Effect.runPromise(
    Runtime.run(Commands, [{ spec: node.spec, load: async () => ({ default: handler }) } as never], {
      version: "test",
    }).pipe(
      Effect.provideService(Console.Console, Object.assign(Object.create(console), { log: () => {} })),
      Effect.provide(Stdio.layerTest({ args: Effect.succeed(args[0] === Commands.spec.name ? args.slice(1) : args) })),
      Effect.provide(NodeServices.layer),
    ) as Effect.Effect<void>,
  )
}
