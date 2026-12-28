// The daily update check and its notice, as in 0.4.2: at most one check a day, and what it did is written to
// `<state>/autoupdate.json` so that the next start (terminal interface or `yukioshi run`) shows it once.
import fs from "node:fs"
import path from "node:path"
import { GITHUB_REPOSITORY } from "./release"

export const CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000
/** After a check that could not learn the latest version, the next one is due this soon instead of in a day. */
export const RETRY_AFTER_FAILED_CHECK_MS = 60 * 60 * 1000
export const STATE_FILE = "autoupdate.json"

export type AvailableReason = "major" | "notify" | "unknown-method" | "not-writable" | "prerelease"

export type Outcome =
  | { kind: "installed"; version: string; from: string; at: number; announced?: boolean }
  | {
      kind: "available"
      version: string
      from: string
      reason: AvailableReason
      command: string
      at: number
      announced?: boolean
    }
  | { kind: "failed"; version: string; from: string; reason: string; at: number; announced?: boolean }

export type State = { checkedAt?: number; latest?: string; outcome?: Outcome }

/** A check is due when none has run in the last day (or the clock went backwards). */
export function isDue(state: State, now = Date.now()) {
  if (!state.checkedAt || now < state.checkedAt) return true
  return now - state.checkedAt >= CHECK_INTERVAL_MS
}

/** The command that updates an installation; without a known install method it is the install script again. */
export function upgradeCommand(installed: boolean, version: string, platform: NodeJS.Platform = process.platform) {
  if (installed) return "yukioshi upgrade"
  const script = `https://raw.githubusercontent.com/${GITHUB_REPOSITORY}/v${version}`
  return platform === "win32" ? `irm ${script}/install.ps1 | iex` : `curl -fsSL ${script}/install | bash`
}

/** The one-line message for an outcome, as seen by a process running `current`. */
export function noticeText(outcome: Outcome, current: string) {
  if (outcome.kind === "installed")
    return outcome.version === current
      ? `YukiOshi was updated to v${outcome.version} automatically.`
      : `YukiOshi v${outcome.version} was installed in the background; it will be used the next time you start yukioshi.`
  if (outcome.kind === "failed")
    return `The automatic update to YukiOshi v${outcome.version} failed (${outcome.reason}); still using v${outcome.from}. Run \`yukioshi upgrade\` to try again.`
  const why =
    outcome.reason === "major"
      ? " (a major version is never installed automatically)"
      : outcome.reason === "not-writable"
        ? ` (cannot replace ${process.execPath} automatically)`
        : ""
  return `YukiOshi v${outcome.version} is available (you have v${outcome.from})${why}. Update with: ${outcome.command}`
}

const text = (value: unknown): value is string => typeof value === "string" && value.length > 0

/** Keeps only well-formed fields, so a damaged or hand-edited state file cannot stop checks or garble notices. */
export function readState(stateDir: string): State {
  try {
    const raw = JSON.parse(fs.readFileSync(path.join(stateDir, STATE_FILE), "utf8"))
    const state: State = {}
    if (Number.isFinite(raw?.checkedAt)) state.checkedAt = raw.checkedAt
    if (text(raw?.latest)) state.latest = raw.latest
    const outcome = raw?.outcome
    if (!outcome || !text(outcome.version) || !text(outcome.from) || typeof outcome.at !== "number") return state
    if (
      outcome.kind === "installed" ||
      (outcome.kind === "failed" && text(outcome.reason)) ||
      (outcome.kind === "available" && text(outcome.reason) && text(outcome.command))
    )
      state.outcome = outcome as Outcome
    return state
  } catch {
    return {}
  }
}

/** False when the state folder cannot be written. That never disturbs the user. */
export function writeState(stateDir: string, state: State) {
  const file = path.join(stateDir, STATE_FILE)
  const temporary = `${file}.${process.pid}.tmp`
  try {
    fs.mkdirSync(stateDir, { recursive: true })
    fs.writeFileSync(temporary, JSON.stringify(state, null, 2) + "\n")
    fs.renameSync(temporary, file)
    return true
  } catch {
    return false
  }
}

/** Returns the outcome that has not been shown yet and marks it shown, so it is shown only once. */
export function takeNotice(stateDir: string): Outcome | undefined {
  const state = readState(stateDir)
  const outcome = state.outcome
  if (!outcome || outcome.announced) return undefined
  // A state dir we cannot write would repeat the notice on every start; better to say nothing.
  if (!writeState(stateDir, { ...state, outcome: { ...outcome, announced: true } })) return undefined
  return outcome
}
