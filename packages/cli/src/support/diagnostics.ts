// Local support helpers for `status`, `logs`, `dump` and `bug-report`. Nothing here sends data anywhere,
// and every line that leaves this module has passed through the core redaction functions.
import { plain } from "@yukioshi/core/background-agents/format"
import { EOL, arch, platform, release, type } from "node:os"
import fs from "node:fs/promises"
import path from "node:path"
import { Effect } from "effect"
import { Redact } from "@yukioshi/core/redact"
import { Service } from "@yukioshi/client/effect/service"
import { Global } from "@yukioshi/util/global"
import { warnSecretOutsideProfile } from "@yukioshi/util/win-private"
import { file as logFile } from "@yukioshi/util/observability/logging"
import { ServiceConfig } from "../services/service-config"
import { YUKIOSHI_CHANNEL, YUKIOSHI_LOCAL, YUKIOSHI_VERSION } from "../version"

// Only the end of the log is read, so a log of tens of megabytes stays cheap to show.
const TAIL_BYTES = 1024 * 1024

export function currentLogFile(): string {
  return logFile(YUKIOSHI_LOCAL, YUKIOSHI_CHANNEL)
}

export function maskText(lines: readonly string[] | string): string {
  return Redact.scrubKnown(Redact.mask(typeof lines === "string" ? lines : lines.join("\n")))
}

// A read that starts inside a private key has its END line without the BEGIN line, so nothing would recognise the
// key lines in front of it: they are dropped with the END line.
function dropKeyRemainder(lines: string[]): string[] {
  let from = 0
  for (let index = 0; index < lines.length; index++) {
    if (/-----BEGIN [A-Z0-9 ]{0,40}PRIVATE KEY/.test(lines[index]!)) break
    if (/-----END [A-Z0-9 ]{0,40}PRIVATE KEY/.test(lines[index]!)) from = index + 1
  }
  return lines.slice(from)
}

// The home folder holds the account name, and these files get attached to public reports. Logged JSON doubles the
// backslashes of a Windows path, and some tools write it with forward slashes.
export function hideHome(text: string, home: string): string {
  if (!home || home === path.parse(home).root) return text
  const forms = new Set([home, home.replaceAll("\\", "\\\\"), home.replaceAll("\\", "/")])
  return [...forms]
    .sort((a, b) => b.length - a.length)
    .reduce((result, form) => result.replaceAll(form, "~"), text)
}

export async function tailLines(file: string, lines: number): Promise<string[]> {
  let handle: fs.FileHandle
  try {
    handle = await fs.open(file, "r")
  } catch {
    return []
  }
  try {
    const { size } = await handle.stat()
    const start = Math.max(0, size - TAIL_BYTES)
    const buffer = Buffer.alloc(size - start)
    await handle.read(buffer, 0, buffer.length, start)
    const all = buffer.toString("utf8").split(/\r?\n/)
    // The first line may start before the bytes we read, so it is dropped when the file is longer.
    if (start > 0) all.shift()
    // Masked as one text and cut afterwards: a private key spans lines, and its first line may be above the cut.
    const masked = maskText(start > 0 ? dropKeyRemainder(all) : all).split("\n")
    while (masked.length > 0 && masked[masked.length - 1] === "") masked.pop()
    // A log line can hold text from a model or a server, so control characters are written as \xNN.
    return masked.slice(-lines).map((line) => plain(line))
  } finally {
    await handle.close()
  }
}

// Reads the background service state from its registration file. It never starts the service.
export const serviceState = Effect.fn("cli.support.service")(function* () {
  const found = yield* Service.discover({ file: yield* ServiceConfig.registrationFile() })
  return found?.url ?? "stopped"
})

export const versionLines = Effect.fn("cli.support.versions")(function* () {
  const global = yield* Global.Service
  return [
    `yukioshi version: ${YUKIOSHI_VERSION} (${YUKIOSHI_CHANNEL})`,
    `os: ${type()} ${release()} ${arch()} (${platform()})`,
    `data: ${global.data}`,
    `config: ${global.config}`,
    `log file: ${currentLogFile()}`,
  ]
})

// The diagnostic text written by `dump` and `bug-report`: versions, paths, service state and the log tail, all masked.
export function diagnosticText(header: string[], logTail: string[]): string {
  const body = [
    "YukiOshi diagnostic report (local file, not sent anywhere)",
    ...header.map((line) => maskText(line)),
    "",
    `--- last ${logTail.length} log lines ---`,
    ...logTail,
  ]
  return hideHome(body.join(EOL) + EOL, Global.Path.home)
}

// Creates the file readable and writable by the user only, and never overwrites an existing file.
export async function writePrivateFile(file: string, text: string): Promise<void> {
  // Windows ignores the mode: a file outside the user profile is readable by others there, and the user is told.
  warnSecretOutsideProfile(file)
  await fs.mkdir(path.dirname(file), { recursive: true, mode: 0o700 })
  await fs.writeFile(file, text, { flag: "wx", mode: 0o600 })
  await fs.chmod(file, 0o600)
}

export function reportFileName(prefix: string): string {
  return `${prefix}-${new Date().toISOString().replace(/[:.]/g, "-")}.txt`
}

export function reportFolder(): string {
  return path.join(Global.Path.state, "diagnostics")
}
