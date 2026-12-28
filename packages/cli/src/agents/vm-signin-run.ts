// The real terminal, question and engine runners of `yukioshi debug vm-signin`, and the three command entries that the
// handlers call. No shell: the engine is started with its arguments as a list. The engine gets only engineEnv().
import { spawn } from "node:child_process"
import { childEnvironment } from "@yukioshi/util/child-env"
import { randomBytes } from "node:crypto"
import { EOL } from "node:os"
import { createInterface } from "node:readline/promises"
import {
  checkAgent,
  engineEnv,
  login,
  removeSignin,
  signinStatus,
  type EngineEnv,
  type SigninAgent,
  type SigninIo,
  type SigninResult,
} from "./vm-signin"
import type { VmEngine } from "./vm-image"

export function capture(program: string, args: readonly string[], env: EngineEnv): Promise<{ code: number; stdout: string }> {
  return new Promise((resolve) => {
    // The output is read here only (listings and inspection); stderr is dropped, never logged.
    const child = spawn(program, [...args], { env: childEnvironment({ parent: env }), shell: false, stdio: ["ignore", "pipe", "ignore"] })
    let stdout = ""
    child.stdout.setEncoding("utf8")
    child.stdout.on("data", (chunk: string) => {
      stdout += chunk
    })
    child.on("error", () => resolve({ code: 127, stdout: "" }))
    child.on("close", (code) => resolve({ code: code ?? 1, stdout }))
  })
}

/** The terminal is inherited: a container's output is never captured or logged by YukiOshi. */
export function runInherit(program: string, args: readonly string[], env: EngineEnv): Promise<number> {
  return new Promise((resolve) => {
    const child = spawn(program, [...args], { env: childEnvironment({ parent: env }), shell: false, stdio: "inherit" })
    child.on("error", () => resolve(127))
    child.on("close", (code) => resolve(code ?? 1))
  })
}

async function ask(question: string): Promise<string> {
  const rl = createInterface({ input: process.stdin, output: process.stdout })
  try {
    return await rl.question(question)
  } finally {
    rl.close()
  }
}

function terminalIo(): SigninIo {
  return {
    terminal: process.stdin.isTTY === true && process.stdout.isTTY === true,
    ask,
    write: (line) => process.stdout.write(`${line}${EOL}`),
    capture,
    run: runInherit,
  }
}

/** The user the sign-in container runs as: this process's own ids. Refused where the system has no such ids. */
function owner(): { uid: number; gid: number } {
  if (typeof process.getuid !== "function" || typeof process.getgid !== "function") {
    throw new Error("the sign-in needs a user id and a group id of this computer")
  }
  return { uid: process.getuid(), gid: process.getgid() }
}

function report(result: SigninResult): number {
  switch (result.status) {
    case "done":
      return result.code
    case "failed":
      return result.code
    case "declined":
    case "absent":
      return 0
    case "no-terminal":
      return 2
    case "refused":
      return 1
  }
}

/** The words after `--` on the command line: the agent program's own words, never the engine's. */
function wordsAfterDash(argv: readonly string[]): string[] {
  const dash = argv.indexOf("--")
  return dash === -1 ? [] : argv.slice(dash + 1)
}

function fail(error: unknown): number {
  process.stderr.write(`${error instanceof Error ? error.message : String(error)}${EOL}`)
  return 2
}

export async function commandLogin(input: { engine: VmEngine; agent: string; image: string }): Promise<number> {
  try {
    const who = owner()
    checkAgent(input.agent)
    const result = await login({
      engine: input.engine,
      agent: input.agent,
      uid: who.uid,
      gid: who.gid,
      image: input.image,
      words: wordsAfterDash(process.argv),
      env: engineEnv(process.env),
      suffix: randomBytes(4).toString("hex"),
      io: terminalIo(),
    })
    return report(result)
  } catch (error) {
    return fail(error)
  }
}

export async function commandStatus(input: { engine: VmEngine }): Promise<number> {
  try {
    const who = owner()
    return report(await signinStatus({ engine: input.engine, uid: who.uid, env: engineEnv(process.env), io: terminalIo() }))
  } catch (error) {
    return fail(error)
  }
}

export async function commandRemove(input: { engine: VmEngine; agent: string }): Promise<number> {
  try {
    const who = owner()
    checkAgent(input.agent)
    return report(
      await removeSignin({
        engine: input.engine,
        agent: input.agent as SigninAgent,
        uid: who.uid,
        env: engineEnv(process.env),
        io: terminalIo(),
      }),
    )
  } catch (error) {
    return fail(error)
  }
}
