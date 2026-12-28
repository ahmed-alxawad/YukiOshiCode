// Reads the git traces of a targeted test run and prints what was slow or never finished. Every run first removes
// secrets from the trace files, because git writes the arguments of each call (a header with a token included)
// into them. Usage: bun windows-targeted-report.ts <trace folder> [--summary]
import { appendFileSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import path from "node:path"

const [folder, flag] = process.argv.slice(2)
if (!folder) throw new Error("usage: windows-targeted-report.ts <trace folder> [--summary]")

// Values of variables that look like secrets are removed by value, whatever the trace shows them as.
const secretValues = Object.entries(process.env)
  .filter(([name, value]) => /TOKEN|SECRET|PASSWORD|KEY|CREDENTIAL|AUTH/i.test(name) && (value?.length ?? 0) >= 8)
  .map(([, value]) => value as string)
  .sort((a, b) => b.length - a.length)

const patterns: [RegExp, string][] = [
  [/([a-z][a-z0-9+.-]*:\/\/)[^\s/"'@]+@/gi, "$1[redacted]@"],
  [/\b(?:gh[pousr]_|github_pat_)[A-Za-z0-9_]{10,}/g, "[redacted]"],
  // A header value can hold a scheme and a space ("Basic abc=="), so the whole rest of the value goes.
  [/((?:proxy-)?authorization\s*[:=]\s*)[^"',;\n]+/gi, "$1[redacted]"],
  [/((?:x-api-key|password|passwd|token|secret|api[_-]?key)\s*[:=]\s*)[^\s"',;]+/gi, "$1[redacted]"],
  [/((?:basic|bearer|token)\s+)[A-Za-z0-9._~+/=-]{8,}/gi, "$1[redacted]"],
]

function scrub(text: string): string {
  let out = text
  for (const value of secretValues) out = out.split(value).join("[redacted]")
  for (const [pattern, replacement] of patterns) out = out.replace(pattern, replacement)
  return out
}

const traceFiles = (dir: string): string[] => {
  try {
    return readdirSync(dir, { recursive: true, withFileTypes: false })
      .map(String)
      .map((name) => path.join(dir, name))
      .filter((file) => /\.(json|jsonl|txt|log)$/i.test(file))
  } catch {
    return []
  }
}

// Trace2 events are JSON lines: "start"/"exit" bracket one git process, "child_start"/"child_exit" one program it started.
type Event = { event: string; sid?: string; child_id?: number; t_abs?: number; argv?: string[]; name?: string }
type Timing = { label: string; seconds: number }

function readEvents(file: string): Event[] {
  return readFileSync(file, "utf8")
    .split("\n")
    .flatMap((line) => {
      try {
        return [JSON.parse(line) as Event]
      } catch {
        return []
      }
    })
}

function summarize(files: string[]) {
  const slow: Timing[] = []
  const unfinished: string[] = []
  const timings: Timing[] = []
  for (const file of files) {
    if (path.basename(file).includes("performance")) {
      for (const line of readFileSync(file, "utf8").split("\n")) {
        const match = /performance: ([\d.]+) s: (.*)$/.exec(line)
        if (match) timings.push({ label: match[2]!, seconds: Number(match[1]) })
      }
      continue
    }
    const open = new Map<string, Event>()
    for (const event of readEvents(file)) {
      if (event.event === "child_start" || event.event === "start") {
        const key = `${event.sid ?? ""}#${event.child_id ?? "p"}`
        open.set(key, event)
      }
      if (event.event === "child_exit" || event.event === "exit") {
        const key = `${event.sid ?? ""}#${event.child_id ?? "p"}`
        const start = open.get(key)
        open.delete(key)
        if (start?.t_abs !== undefined && event.t_abs !== undefined)
          slow.push({ label: (start.argv ?? [start.name ?? "git"]).join(" "), seconds: event.t_abs - start.t_abs })
      }
    }
    for (const start of open.values())
      unfinished.push(`${path.basename(file)}: ${(start.argv ?? [start.name ?? "?"]).join(" ")}`)
  }
  return {
    slowest: [...slow, ...timings].sort((a, b) => b.seconds - a.seconds).slice(0, 10),
    unfinished: unfinished.slice(0, 20),
  }
}

// Command lines only, never the environment: Windows reports it in Win32_Process only as CommandLine, Linux via args.
function runningPrograms(): string[] {
  const list = Bun.spawnSync(
    process.platform === "win32"
      ? [
          "powershell",
          "-NoProfile",
          "-Command",
          "Get-CimInstance Win32_Process | ForEach-Object { '{0} {1} {2}' -f $_.ProcessId, $_.Name, $_.CommandLine }",
        ]
      : ["ps", "-eo", "pid=,comm=,args="],
  )
  const lines = new TextDecoder().decode(list.stdout).split(/\r?\n/)
  const wanted = /^(git|bun|node|sh|bash|dash|cmd|powershell|pwsh|sleep|ssh|yukioshi)/i
  return lines
    .map((line) => line.trim())
    .filter((line) => {
      const match = /^(\d+)\s+(\S+)/.exec(line)
      return match !== null && Number(match[1]) !== process.pid && wanted.test(path.basename(match[2]!))
    })
    .map((line) => scrub(line).slice(0, 240))
    .slice(0, 30)
}

// Scrub first: the files are uploaded as artifacts, so this runs whether the tests passed or not.
const files = traceFiles(folder)
for (const file of files) writeFileSync(file, scrub(readFileSync(file, "utf8")))

if (flag === "--summary") {
  const { slowest, unfinished } = summarize(files)
  const lines = [
    "## Git calls and programs (windows-targeted)",
    "",
    "Slowest calls (seconds):",
    ...slowest.map((item) => `  ${item.seconds.toFixed(3)}  ${scrub(item.label).slice(0, 200)}`),
    "",
    `Calls that started and never ended (${unfinished.length} shown):`,
    ...unfinished.map((item) => `  ${scrub(item).slice(0, 240)}`),
    "",
    "Programs running now (name and command line only):",
    ...runningPrograms().map((line) => `  ${line}`),
  ]
  const text = lines.join("\n")
  console.log(text)
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, "```\n" + text + "\n```\n")
}
