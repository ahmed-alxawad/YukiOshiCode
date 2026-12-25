// `yukioshi agents service install | remove | status | run`. Install and remove change files and the system's
// service list, so they run only when the user asks, with the plan printed first. `run` is what the service starts.

import { Effect } from "effect"
import os from "os"
import path from "path"
import { Global } from "@yukioshi/core/global"
import { Config } from "@/config/config"
import { CliError, fail } from "../cli/effect-cmd"
import * as UI from "../cli/ui"
import { errorMessage } from "../util/error"
import { embeddedBackend } from "../agent-backend/embedded"
import { carriedEnv, getYukioshiBinary } from "../schedule/system"
import { parseSettings } from "./settings"
import { runService } from "./service-run"
import { installService, removeService, runCommand, serviceStatus, servicePlan, stableProgram, type ServiceContext } from "./service-manage"

const USAGE = "Use: yukioshi agents service install | remove | status (install and remove take --yes)."

function context(stable: boolean): ServiceContext {
  return {
    platform: process.platform,
    home: process.env.YUKIOSHI_TEST_HOME ?? process.env.HOME ?? os.homedir(),
    env: carriedEnv(),
    pathEnv: process.env.PATH ?? "",
    binary: stable ? stableProgram(getYukioshiBinary()) : getYukioshiBinary(),
    stateDir: Global.Path.state,
    dataDir: Global.Path.data,
    uid: process.getuid?.() ?? 0,
    user: `${process.env.USERDOMAIN ?? ""}\\${process.env.USERNAME ?? ""}`,
    run: runCommand,
  }
}

async function assertInstallable(ctx: ServiceContext): Promise<void> {
  if (!path.basename(ctx.binary).startsWith("yukioshi")) {
    throw new Error("The service needs an installed YukiOshi Code. Running from source has no program to start.")
  }
  if (!(await embeddedBackend())) {
    throw new Error("This YukiOshi Code build has no agent backend, so the service cannot start one. Use a release build.")
  }
}

async function manage(action: string, yes: boolean): Promise<void> {
  if (action === "status") {
    UI.println(...(await serviceStatus(context(false))))
    return
  }
  if (action !== "install" && action !== "remove") throw new Error(USAGE)
  if (process.env.YUKIOSHI_MODEL_SHELL === "1") {
    throw new Error("The service cannot be installed or removed from a model shell. Ask the user to run it.")
  }
  const ctx = context(action === "install")
  if (action === "install") await assertInstallable(ctx)
  UI.println(...servicePlan(ctx))
  if (!yes) {
    UI.println(`Nothing has been changed. Run \`yukioshi agents service ${action} --yes\` to ${action} it.`)
    return
  }
  UI.println(...(action === "install" ? await installService(ctx) : await removeService(ctx)))
}

/** `run` starts the backend for the service, unless agents are turned off in the configuration. */
function runFromService() {
  return Effect.gen(function* () {
    const cfg = yield* Config.use.get()
    const settings = parseSettings(cfg.agents)
    if (!settings.ok) return yield* fail(settings.message)
    if (!settings.value.enabled) {
      UI.println("The agents are turned off (agents.enabled is false), so the service starts nothing.")
      return 0
    }
    return yield* Effect.tryPromise({
      try: () => runService(Global.Path.data),
      catch: (error) => new CliError({ message: `The agent service could not run: ${errorMessage(error)}` }),
    })
  })
}

/** The exit code of `run` becomes the process exit code, so the service sees how the backend ended. */
export function serviceCommand(words: readonly string[], yes: boolean) {
  const [action = ""] = words
  if (action === "run") {
    return runFromService().pipe(Effect.tap((code) => Effect.sync(() => (process.exitCode = code))))
  }
  return Effect.tryPromise({
    try: () => manage(action, yes),
    catch: (error) => new CliError({ message: errorMessage(error) }),
  })
}
