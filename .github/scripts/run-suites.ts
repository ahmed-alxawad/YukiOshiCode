// Runs the test suites of the chosen packages, one after another, into the log named by TEST_LOG. A script and not
// shell code: on Windows the step runs under PowerShell, because the sandbox cannot start Git's sh while a Git Bash
// runs outside it. Every package runs even when an earlier one failed. The job summary lists the failing tests.
import { appendFileSync, writeFileSync } from "node:fs"
import path from "node:path"

const allowed = ["core", "cli", "tui", "server", "sandbox", "client", "util", "agents"]
const words = (value: string | undefined) => (value ?? "").split(/\s+/).filter(Boolean)
const packages = words(process.env.PACKAGES)
const unknown = packages.filter((name) => !allowed.includes(name))
if (packages.length === 0 || unknown.length > 0) throw new Error(`unknown packages: ${unknown.join(" ") || "none"}`)

// The tests call printf, touch and other tools that come with Git.
const key = Object.keys(process.env).find((name) => name.toUpperCase() === "PATH") ?? "PATH"
if (process.platform === "win32")
  process.env[key] += path.delimiter + path.join(process.env.ProgramFiles ?? "C:\\Program Files", "Git", "usr", "bin")

const log = process.env.TEST_LOG || "test-output.log"
const summary = process.env.GITHUB_STEP_SUMMARY
writeFileSync(log, "")
const decoder = new TextDecoder()
const emit = (chunk: string | Uint8Array) => {
  process.stdout.write(chunk)
  appendFileSync(log, chunk)
}
const pump = async (stream: ReadableStream<Uint8Array>, collected: { text: string }) => {
  for await (const chunk of stream) {
    collected.text += decoder.decode(chunk, { stream: true })
    emit(chunk)
  }
}

// bun test prints one "(fail) <test name>" line per failed test. Only the names go to the summary, never the output.
const failedTests = (text: string) =>
  text
    .split(/\r?\n/)
    .filter((line) => line.startsWith("(fail)"))
    .map((line) => line.slice(0, 200))

let failed = false
for (const name of packages) {
  emit(`=== package ${name} ===\n`)
  const child = Bun.spawn([process.execPath, "run", "test", ...words(process.env.FILES)], {
    cwd: path.join("packages", name),
    env: process.env,
    stdout: "pipe",
    stderr: "pipe",
  })
  const output = { text: "" }
  await Promise.all([pump(child.stdout, output), pump(child.stderr, output)])
  const code = await child.exited
  if (code !== 0) failed = true
  if (summary) {
    const failures = failedTests(output.text)
    const lines = [`### ${name}: ${code === 0 ? "passed" : `failed (exit ${code})`}`, ""]
    if (code !== 0 && failures.length === 0) lines.push("No failing test lines found: see the log artifact.", "")
    if (failures.length > 0) lines.push(`Failing tests (${failures.length}, first 40):`, "", "```text", ...failures.slice(0, 40), "```", "")
    appendFileSync(summary, lines.join("\n") + "\n")
  }
}
process.exit(failed ? 1 : 0)
