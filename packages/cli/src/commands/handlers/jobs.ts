// `yukioshi jobs`: connects to the agent backend of this user and hands the words to the thin client (agents/jobs.ts).
import { Effect } from "effect"
import { connect } from "@yukioshi/agents"
import { openClient } from "@yukioshi/core/background-agents/client"
import { settingsNoticeText } from "@yukioshi/core/background-agents/settings-notice"
import { folderSettings } from "../../agents/folder-settings"
import { createInterface } from "node:readline/promises"
import { childEnvironment } from "@yukioshi/util/child-env"
import { Global } from "@yukioshi/util/global"
import { Commands } from "../commands"
import { Config } from "../../config"
import { embeddedBackend } from "../../agent-backend/embedded"
import { runJobs, runPauseAction } from "../../agents/jobs"
import { readPause, writePause } from "@yukioshi/core/background-agents/pause"
import { queuePauseText, setQueuePause } from "@yukioshi/core/background-agents/queue-pause"
import { backendProgram, runServiceAction, type ServiceAction } from "../../agents/backend-args"
import { execFile } from "node:child_process"
import { installEmbedded, recordServiceProgram } from "@yukioshi/agents"
import { Runtime } from "../../framework/runtime"

/** The user's pause file in the data folder. Read before new work; written only by `pause` and `unpause`. */
const pauseAccess = {
  read: () => readPause(Global.Path.data),
  write: (paused: boolean) => writePause(Global.Path.data, paused),
}

// The backend's queue follows the pause when a backend runs. Not running: nothing to hold now; its next connect does.
const queueAccess = async (paused: boolean): Promise<string | undefined> => {
  const client = await connect({ dataDir: Global.Path.data, startIfMissing: false, program: process.env.YUKIOSHI_AGENTD, embedded: embeddedBackend }).catch(() => undefined)
  if (!client) return undefined
  try {
    await setQueuePause(client, paused)
    return undefined
  } catch (error) {
    return queuePauseText(error, paused)
  } finally {
    await client.close()
  }
}

/** Shows the sessions of the folder and reads the number of the one to use. */
async function chooseSession(listing: {
  readonly sessions: readonly { id: string; title: string | null; possibly_in_use?: boolean }[]
}) {
  listing.sessions.forEach((session, index) =>
    process.stdout.write(
      `${index + 1}. ${session.title ?? "(untitled)"}  ${session.id}${session.possibly_in_use ? "  (may be open elsewhere)" : ""}\n`,
    ),
  )
  const readline = createInterface({ input: process.stdin, output: process.stdout })
  try {
    const answer = Number(await readline.question("Enter a session number (or press Enter to cancel): "))
    return Number.isInteger(answer) && answer >= 1 ? listing.sessions[answer - 1]?.id : undefined
  } finally {
    readline.close()
  }
}

async function askYesNo(question: string) {
  const readline = createInterface({ input: process.stdin, output: process.stdout })
  try {
    return /^y(es)?$/i.test((await readline.question(`${question} [y/N] `)).trim())
  } finally {
    readline.close()
  }
}

export default Runtime.handler(Commands.commands.jobs, (input) =>
  Effect.gen(function* () {
    // The settings come from yukioshi.json, read as the server reads them. A copy in cli.json is not used, but an off
    // switch there is never ignored.
    const cliCopy = (yield* (yield* Config.Service).get()).background_agents
    if (cliCopy !== undefined) {
      process.stderr.write("background_agents belongs in yukioshi.json: the copy in cli.json is ignored (only \"enabled\": false there still counts).\n")
    }
    const settings = yield* folderSettings(process.cwd())
    if (!settings.ok) {
      process.stderr.write(settings.message + "\n")
      process.exitCode = 2
      return
    }
    if (cliCopy?.enabled === false || !settings.value.enabled) {
      process.stderr.write(
        "Background agents are turned off (\"enabled\": false in yukioshi.json or cli.json). To turn them on, set \"enabled\": true there or remove that line.\n",
      )
      process.exitCode = 1
      return
    }
    const words = [...input.words]
    const word = words[0]
    if (word === "pause" || word === "unpause") {
      // No backend is opened for these: opening one would start it.
      process.exitCode = yield* Effect.promise(() =>
        runPauseAction(word, {
          isTerminal: Boolean(process.stdin.isTTY && process.stdout.isTTY),
          pause: pauseAccess,
          queue: queueAccess,
          out: (text) => process.stdout.write(text + "\n"),
          err: (text) => process.stderr.write(text + "\n"),
        }),
      )
      return
    }
    if (words[0] === "service") {
      // The backend program owns the service: this only runs its `service` call and shows its answer.
      const action = words[1]
      if (action !== "install" && action !== "remove" && action !== "status") {
        process.stderr.write("Usage: yukioshi jobs service install | remove | status [--yes]. Install and remove also need --yes.\n")
        process.exitCode = 2
        return
      }
      // Install and remove change files and the system's service list: they run only with --yes.
      if ((action === "install" || action === "remove") && !input.yes) {
        process.stdout.write(`Nothing has been changed. Run \`yukioshi jobs service ${action} --yes\` to ${action} it.\n`)
        return
      }
      const dataDir = Global.Path.data
      const program = yield* Effect.promise(() =>
        backendProgram({ explicit: process.env.YUKIOSHI_AGENTD, embedded: embeddedBackend, dataDir, install: (embedded, dir) => installEmbedded(dir, embedded) }),
      )
      const runner = (file: string, args: string[]) =>
        new Promise<{ code: number; output: string }>((resolve) =>
          execFile(file, args, { timeout: 60_000, env: childEnvironment() }, (error, stdout, stderr) =>
            resolve({ code: error ? (typeof error.code === "number" ? error.code : 1) : 0, output: stdout + stderr }),
          ),
        )
      const answer = yield* Effect.promise(() =>
        runServiceAction(program, action as ServiceAction, dataDir, runner).then(
          (text) => ({ ok: true as const, text }),
          (error: Error) => ({ ok: false as const, text: error.message }),
        ),
      )
      // So that an update does not delete the copy of the backend that the service starts.
      if (answer.ok && action !== "status") {
        yield* Effect.promise(() => recordServiceProgram(dataDir, action === "install" ? program : undefined))
      }
      process.stdout.write(answer.text + "\n")
      process.exitCode = answer.ok ? 0 : 1
      return
    }
    const flags = [
      ...(input.json ? ["--json"] : []),
      ...(input.stdin ? ["--stdin"] : []),
      ...(input.new ? ["--new"] : []),
      ...(input.pick ? ["--pick"] : []),
      ...(input.worktree ? ["--worktree"] : []),
      ...(input.fresh ? ["--fresh"] : []),
      ...(input.all ? ["--all"] : []),
      ...(input.agents ? ["--agents"] : []),
      ...(input.yes ? ["--yes"] : []),
    ]
    const valued = [
      ["--agent", input.agent],
      ["--session", input.session],
      ["--model", input.model],
      ["--title", input.title],
      ["--seconds", input.seconds],
      ["--scope", input.scope],
      ["--option", input.option],
      ["--text", input.text],
      ["--mode", input.mode],
      ["--network", input.network],
    ] as const
    for (const [name, value] of valued) {
      if (value._tag === "Some") flags.push(name, String(value.value))
    }
    const client = yield* Effect.promise(() =>
      openClient({
        dataDir: Global.Path.data,
        program: process.env.YUKIOSHI_AGENTD,
        embedded: embeddedBackend,
        connect,
        backend: settings.value,
        // A change of the backend's settings is said on stderr, next to the job's own output.
        onSettings: (notices) => {
          for (const notice of notices) process.stderr.write(settingsNoticeText(notice) + "\n")
        },
      }),
    )
    try {
      process.exitCode = yield* Effect.promise(() =>
        runJobs([...words, ...flags], {
          client,
          settings: settings.value,
          directory: process.cwd(),
          isTerminal: Boolean(process.stdin.isTTY && process.stdout.isTTY),
          choose: chooseSession,
          confirm: askYesNo,
          pause: pauseAccess,
          out: (text) => process.stdout.write(text + "\n"),
          err: (text) => process.stderr.write(text + "\n"),
        }),
      )
    } finally {
      yield* Effect.promise(() => client.close())
    }
  }),
)
