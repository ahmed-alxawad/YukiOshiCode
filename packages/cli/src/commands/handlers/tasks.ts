import { OpenCode } from "@yukioshi/client"
import type { OpenCodeClient } from "@yukioshi/client/promise"
import { Service } from "@yukioshi/client/effect/service"
import { Effect, Option } from "effect"
import { EOL } from "node:os"
import { Commands } from "../commands"
import { Global } from "@yukioshi/util/global"
import { databasePath } from "../../database-path"
import { Runtime } from "../../framework/runtime"
import { ServerConnection } from "../../services/server-connection"
import { errorMessage } from "../../util/error"

function age(ms: number) {
  const seconds = Math.max(0, Math.round(ms / 1000))
  if (seconds < 90) return `${seconds}s`
  if (seconds < 5400) return `${Math.round(seconds / 60)}m`
  return `${Math.round(seconds / 3600)}h`
}

type SessionLine = { sessionID: string; directory: string; title: string; state: string; updated: number }

function printSessions(format: string, sessions: ReadonlyArray<SessionLine>) {
  if (format === "json") {
    process.stdout.write(JSON.stringify({ sessions }, null, 2) + EOL)
    return
  }
  if (sessions.length === 0) process.stdout.write(`No sessions found.${EOL}`)
  for (const row of sessions) {
    const idle = age(Date.now() - row.updated).padStart(4)
    process.stdout.write(`${row.sessionID}  ${row.state.padEnd(7)}  ${idle}  ${row.directory}  ${row.title}${EOL}`)
  }
}

async function runAll(format: string, client: OpenCodeClient) {
  const active = await client.session.active()
  const found: SessionLine[] = []
  let cursor: string | undefined
  do {
    const page = await client.session.list(cursor ? { cursor } : { archived: false, limit: 100, order: "desc" })
    for (const session of page.data)
      found.push({
        sessionID: session.id,
        directory: session.location.directory,
        title: session.title ?? "",
        state: session.id in active ? "running" : "idle",
        updated: session.time.updated,
      })
    cursor = page.cursor.next ?? undefined
  } while (cursor)
  printSessions(format, found)
}

/** No server: the database tells, and the process daemon whether its commands still run. */
const stored = Effect.fnUntraced(function* (input: Runtime.Input<typeof Commands.commands.tasks>) {
  // Loaded here so that the command starts fast when a server answers.
  const { JobStored } = yield* Effect.promise(() => import("@yukioshi/core/job/stored"))
  const file = databasePath((yield* Global.Service).data)
  if (input.all) return printSessions(input.format, yield* Effect.promise(() => JobStored.sessions(file)))
  const sessionID =
    Option.getOrUndefined(input.session) ??
    (yield* Effect.promise(() => JobStored.latestSession(file, process.cwd())))
  if (sessionID === undefined) return yield* Effect.fail(new Error("No sessions found. Pass --session."))
  const running = yield* JobStored.daemonShells
  const tasks = yield* Effect.promise(() => JobStored.tasks(file, sessionID, running))
  if (input.format === "json") {
    process.stdout.write(JSON.stringify({ sessionID, tasks }, null, 2) + EOL)
    return
  }
  if (tasks.length === 0) {
    process.stdout.write(`No background jobs or subagents in ${sessionID}.${EOL}`)
    return
  }
  for (const task of tasks) {
    const since = age(Date.now() - task.started)
    process.stdout.write(`${task.kind.padEnd(8)} ${task.id}  ${task.status}  ${since}  ${task.label}${EOL}`)
  }
})

async function run(input: Runtime.Input<typeof Commands.commands.tasks>, client: OpenCodeClient) {
  const cwd = process.cwd()
  let sessionID = Option.getOrUndefined(input.session)
  if (sessionID === undefined) {
    // The latest root session of this project, as `yukioshi session` picks it.
    const location = await client.location.get({ location: { directory: cwd } })
    const page = await client.session.list({
      directory: location.directory,
      parentID: null,
      archived: false,
      limit: 1,
      order: "desc",
    })
    const latest = page.data[0]
    if (!latest) throw new Error("No sessions found. Pass --session.")
    sessionID = latest.id
  }

  // Lists the jobs the server still holds: running ones, and finished ones no one has read yet.
  const data = await client.experimental.job.list({ sessionID, descendants: true })
  if (input.format === "json") {
    process.stdout.write(JSON.stringify({ sessionID, tasks: data }, null, 2) + EOL)
    return
  }
  if (data.length === 0) {
    process.stdout.write(`No background jobs or subagents in ${sessionID}.${EOL}`)
    return
  }
  const now = Date.now()
  for (const job of data) {
    const label = job.kind === "shell" ? job.command : (job.title ?? job.kind)
    process.stdout.write(
      `${job.kind.padEnd(8)} ${job.id}  ${job.status}  ${age(now - job.time.started)}  ${label}${EOL}`,
    )
    if (job.progress?.message) process.stdout.write(`    ${job.progress.message}${EOL}`)
  }
}

const handler = Effect.fn("cli.tasks")(function* (input: Runtime.Input<typeof Commands.commands.tasks>) {
  // Read-only: no server is started for this.
  const server = yield* ServerConnection.resolve({ autostart: false }).pipe(
    Effect.catch(() => Effect.succeed(undefined)),
  )
  if (!server) return yield* stored(input)
  const client = OpenCode.make({ baseUrl: server.endpoint.url, headers: Service.headers(server.endpoint) })
  yield* Effect.tryPromise({ try: () => (input.all ? runAll(input.format, client) : run(input, client)), catch: (cause) => cause })
})

export default Runtime.handler(Commands.commands.tasks, (input) =>
  handler(input).pipe(
    Effect.catch((error) =>
      Effect.sync(() => {
        process.stderr.write(errorMessage(error) + EOL)
        process.exitCode = 1
      }),
    ),
  ),
)
