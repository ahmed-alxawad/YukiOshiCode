import { AppProcess } from "@yukioshi/util/process"
import { Effect } from "effect"
import { ChildProcess } from "effect/process"
import { interactiveProblem } from "../../ui/prompt"
import { spawn } from "node:child_process"
import { Commands } from "../commands"
import { Runtime } from "../../framework/runtime"
import { childEnvironment } from "@yukioshi/util/child-env"

declare const YUKIOSHI_CLI_NAME: string | undefined

const SAFE_NAME = /^[A-Za-z0-9._-]+$/
const CLI = typeof YUKIOSHI_CLI_NAME === "string" ? YUKIOSHI_CLI_NAME : "yukioshi"

type PullRequestInfo = {
  readonly isCrossRepository?: boolean
  readonly headRepository?: { readonly name?: unknown }
  readonly headRepositoryOwner?: { readonly login?: unknown }
  readonly headRefName?: unknown
}

function parseInfo(text: string): PullRequestInfo | undefined {
  try {
    const value: unknown = JSON.parse(text)
    return value && typeof value === "object" ? (value as PullRequestInfo) : undefined
  } catch {
    return undefined
  }
}

// Checks out a GitHub pull request branch with gh, adds the fork's remote for a cross-repository pull request,
// and then starts YukiOshi in that checkout. No pull request text is read or sent anywhere.
export default Runtime.handler(
  Commands.commands.pr,
  Effect.fn("cli.pr")(function* (input) {
    // Checked before the checkout, which changes the branch of the repository.
    const terminal = interactiveProblem({ command: `${CLI} pr`, stdin: true })
    if (terminal) {
      process.stderr.write(terminal + "\n")
      process.exitCode = 1
      return
    }
    if (!/^[1-9]\d*$/.test(input.number))
      return yield* Effect.fail(
        new Error(`"${input.number}" is not a pull request number. Pass the number, for example \`${CLI} pr 123\`.`),
      )
    const number = input.number
    const branch = `pr/${number}`
    const appProcess = yield* AppProcess.Service
    const run = (command: string, args: ReadonlyArray<string>) =>
      appProcess
        .run(ChildProcess.make(command, args, { env: childEnvironment(), extendEnv: false, stdin: "ignore", killSignal: "SIGKILL" }), {
          maxOutputBytes: 1024 * 1024,
        })
        .pipe(Effect.catch(() => Effect.succeed(undefined)))

    const repository = yield* run("git", ["rev-parse", "--show-toplevel"])
    if (!repository || repository.exitCode !== 0)
      return yield* Effect.fail(
        new Error(
          `This folder is not a git repository. \`${CLI} pr\` checks out a GitHub pull request, so run it from inside a clone of the repository (cd into it first).`,
        ),
      )

    process.stdout.write(`Fetching and checking out PR #${number}...\n`)
    const checkout = yield* run("gh", ["pr", "checkout", number, "--branch", branch, "--force"])
    if (!checkout || checkout.exitCode !== 0)
      return yield* Effect.fail(
        new Error(
          `Could not check out PR #${number}. This needs the GitHub CLI: install it from https://cli.github.com, run \`gh auth login\`, and check that the PR number exists in this repository (\`gh pr list\`).`,
        ),
      )

    const view = yield* run("gh", [
      "pr",
      "view",
      number,
      "--json",
      "headRepository,headRepositoryOwner,isCrossRepository,headRefName",
    ])
    const info = view && view.exitCode === 0 ? parseInfo(view.stdout.toString("utf8")) : undefined
    const owner = info?.headRepositoryOwner?.login
    const name = info?.headRepository?.name
    const ref = info?.headRefName
    if (
      info?.isCrossRepository === true &&
      typeof owner === "string" &&
      typeof name === "string" &&
      typeof ref === "string" &&
      SAFE_NAME.test(owner) &&
      SAFE_NAME.test(name) &&
      SAFE_NAME.test(ref)
    ) {
      const remotes = yield* run("git", ["remote"])
      if (!remotes?.stdout.toString("utf8").split("\n").includes(owner)) {
        yield* run("git", ["remote", "add", owner, `https://github.com/${owner}/${name}.git`])
        process.stdout.write(`Added fork remote: ${owner}\n`)
      }
      yield* run("git", ["branch", `--set-upstream-to=${owner}/${ref}`, branch])
    }

    process.stdout.write(`Successfully checked out PR #${number} as branch '${branch}'\n\nStarting ${CLI}...\n\n`)
    const code = yield* Effect.tryPromise({
      try: () =>
        new Promise<number>((resolve, reject) => {
          const child = spawn(CLI, [], { stdio: "inherit", cwd: process.cwd() })
          child.on("error", reject)
          child.on("exit", (exitCode) => resolve(exitCode ?? 1))
        }),
      catch: (cause) => new Error(`Could not start ${CLI}: ${cause instanceof Error ? cause.message : String(cause)}`),
    })
    if (code !== 0) {
      process.exitCode = code
      process.stderr.write(
        `${CLI} exited with code ${code} after checking out PR #${number}. The branch ${branch} is checked out; run \`${CLI}\` to continue, or \`${CLI} --print-logs\` to see why it stopped.\n`,
      )
    }
  }),
)
