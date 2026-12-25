import { EOL } from "os"
import { cmd } from "../cmd"
import { embeddedBackend, extractBackend } from "../../../agent-backend/embedded"

const START_TIMEOUT_MS = 20_000

// Starts the embedded backend once and checks the version it reports, as the release checks do.
export const AgentdCommand = cmd({
  command: "agentd",
  describe: "start the embedded agent backend once and check its version",
  builder: (yargs) => yargs,
  handler: async () => {
    const embedded = await embeddedBackend()
    if (!embedded) {
      process.stderr.write(
        "This build of yukioshi does not include the agent backend (yukioshi-agentd). " +
          "Install a release, or build with the backend in packages/opencode/agentd." +
          EOL,
      )
      process.exitCode = 1
      return
    }

    const program = await extractBackend(embedded)
    const child = Bun.spawn([program, "--version"], { stdout: "pipe", stderr: "pipe" })
    const timer = setTimeout(() => child.kill(), START_TIMEOUT_MS)
    const [stdout, stderr, code] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ])
    clearTimeout(timer)

    const reported = stdout.trim()
    if (code !== 0 || reported !== embedded.version) {
      process.stderr.write(
        `The agent backend did not report version ${embedded.version} (exit ${code}, output "${reported}").${EOL}${stderr}`,
      )
      process.exitCode = 1
      return
    }
    process.stdout.write(`agent backend ${reported}${EOL}`)
  },
})
