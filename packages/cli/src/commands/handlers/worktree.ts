import { YukiOshi } from "@yukioshi/client"
import type { YukiOshiClient } from "@yukioshi/client/promise"
import { Service } from "@yukioshi/client/effect/service"
import { Effect, Option } from "effect"
import { internalGitArgs } from "@yukioshi/core/git-internal"
import { gitExecutable } from "@yukioshi/core/util/git-executable"
import { execFile } from "node:child_process"
import { EOL } from "node:os"
import path from "node:path"
import { promisify } from "node:util"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { createWorktreeLocation } from "../../session-target"
import { planPrune } from "../../worktree-prune"
import { Global } from "@yukioshi/util/global"
import { errorMessage } from "../../util/error"
import { createInterface } from "node:readline/promises"

const execGit = promisify(execFile)

/** Run git in a directory and return its non-empty output lines; a failing git reads as no lines. */
async function gitLines(args: string[], cwd: string): Promise<string[]> {
  const result = await execGit(gitExecutable(), internalGitArgs(args), { cwd }).catch(() => undefined)
  if (!result) return []
  return result.stdout.split("\n").filter((line) => line.trim() !== "")
}

async function run(input: Runtime.Input<typeof Commands.commands.worktree>, client: YukiOshiClient) {
  const cwd = process.cwd()
  const name = Option.getOrUndefined(input.name)
  const location = await client.location.get({ location: { directory: cwd } })
  const projectID = location.project.id
  const list = () => client.worktree.list({ projectID })

  if (input.action === "list") {
    const items = await list()
    if (items.length === 0) process.stdout.write(`No worktrees. Create one with: yukioshi worktree new <name>${EOL}`)
    for (const item of items) process.stdout.write(`${path.basename(item.directory)}  ${item.directory}${EOL}`)
    return
  }

  if (input.action === "new") {
    const created = await createWorktreeLocation({ client, location: { directory: cwd }, name })
    const named = created.branch ? ` on branch ${created.branch}` : ""
    process.stderr.write(`Created worktree ${path.basename(created.root)}${named}.${EOL}`)
    process.stdout.write(created.root + EOL)
    process.stdout.write(
      `Start a session in it: yukioshi --worktree ${name ?? ""}, or yukioshi run --worktree ${name ?? ""} "..."${EOL}`,
    )
    return
  }

  if (input.action === "prune") {
    await prune({ client, projectID, cwd, items: await list(), yes: input.yes })
    return
  }

  if (!name) throw new Error(`worktree ${input.action} needs a name; see yukioshi worktree list`)
  const found = (await list()).find((item) => path.basename(item.directory) === name)
  if (!found) throw new Error(`No worktree named ${name}; see yukioshi worktree list`)

  if (input.action === "path") {
    // Stdout only, for `cd "$(yukioshi worktree path <name>)"`.
    process.stdout.write(found.directory + EOL)
    return
  }

  // remove deletes the worktree's files and its branch, so never drop work without asking: uncommitted
  // changes, or commits on the branch that are not on the branch you are working on.
  const branch = (await gitLines(["rev-parse", "--abbrev-ref", "HEAD"], found.directory))[0]
  const named = branch !== undefined && branch !== "HEAD" ? branch : undefined
  const changes = await gitLines(["status", "--short"], found.directory)
  const unmerged = named ? await gitLines(["log", "--oneline", `HEAD..${named}`], cwd) : []
  if ((changes.length || unmerged.length) && !input.yes) {
    const parts = [
      ...(changes.length ? [`${changes.length} uncommitted change${changes.length === 1 ? "" : "s"}`] : []),
      ...(unmerged.length
        ? [`${unmerged.length} commit${unmerged.length === 1 ? "" : "s"} on ${named} not on your current branch`]
        : []),
    ]
    throw new Error(
      `Worktree ${name} has ${parts.join(" and ")}. Merge or save that work first, or run again with --yes to delete it.`,
    )
  }
  await client.worktree.remove({ projectID, directory: found.directory, force: input.yes })
  process.stdout.write(`Removed worktree ${name}${named ? ` and its branch ${named}` : ""}.${EOL}`)
}

/** The folders of the sessions that are running now; "unknown" when the server does not answer. */
async function runningFolders(client: YukiOshiClient): Promise<string[] | "unknown"> {
  try {
    const active = await client.session.active()
    return await Promise.all(
      Object.keys(active).map(async (sessionID) => (await client.session.get({ sessionID })).location.directory),
    )
  } catch {
    return "unknown"
  }
}

/**
 * Removes the worktrees that hold no work: made by YukiOshi, clean, and with every commit already on the current
 * branch. Lists them, then asks; with no terminal it removes nothing. Kept worktrees are listed with the reason.
 */
async function prune(input: {
  client: YukiOshiClient
  projectID: string
  cwd: string
  items: { directory: string }[]
  yes: boolean
}) {
  const plan = async (items: { directory: string }[]) =>
    planPrune({
      items,
      cwd: input.cwd,
      root: path.join(Global.Path.data, "worktree"),
      busy: await runningFolders(input.client),
    })
  const { candidates, kept } = await plan(input.items)
  for (const line of kept) process.stdout.write(`${line}${EOL}`)
  if (candidates.length === 0) {
    process.stdout.write(`Nothing to prune.${EOL}`)
    return
  }
  process.stdout.write(`Clean worktrees whose work is already on your current branch:${EOL}`)
  for (const item of candidates) process.stdout.write(`  ${item.name}  (branch ${item.branch})${EOL}`)
  if (!input.yes) {
    // Without a terminal nobody can confirm, so nothing is removed.
    if (!process.stdin.isTTY) {
      process.stdout.write(`Not removed: no terminal to confirm. Run again in a terminal, or add --yes.${EOL}`)
      return
    }
    const readline = createInterface({ input: process.stdin, output: process.stdout })
    const answer = await readline.question("Remove these worktrees? [y/N] ").finally(() => readline.close())
    if (answer.trim().toLowerCase() !== "y") {
      process.stdout.write(`Not removed.${EOL}`)
      return
    }
  }
  // Looked at again after the answer: work may have started while the question was open.
  const still = new Set((await plan(candidates)).candidates.map((item) => item.directory))
  for (const item of candidates) {
    if (!still.has(item.directory)) {
      process.stdout.write(`Kept ${item.name}: it changed or came into use meanwhile.${EOL}`)
      continue
    }
    // force stays false: if git finds uncommitted work since the check, it refuses and the worktree stays.
    await input.client.worktree
      .remove({ projectID: input.projectID, directory: item.directory, force: false })
      .then(() => process.stdout.write(`Removed worktree ${item.name}.${EOL}`))
      .catch((error: unknown) => process.stdout.write(`Kept ${item.name}: ${errorMessage(error)}${EOL}`))
  }
}

const handler = Effect.fn("cli.worktree")(function* (input: Runtime.Input<typeof Commands.commands.worktree>) {
  const server = yield* ServerConnection.resolve()
  const client = YukiOshi.make({ baseUrl: server.endpoint.url, headers: Service.headers(server.endpoint) })
  yield* Effect.tryPromise({ try: () => run(input, client), catch: (cause) => cause })
})

export default Runtime.handler(Commands.commands.worktree, (input) =>
  handler(input).pipe(
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  ),
)
