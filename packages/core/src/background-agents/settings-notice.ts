import type { SettingsNotice } from "@yukioshi/agents"

/**
 * The sentence a user reads for one change of the backend settings. Each client shows it its own way: the cli on stderr,
 * the TUI as a toast, the core log. It says what counts now, what counts later, and what the user has to do.
 */
export function settingsNoticeText(notice: SettingsNotice): string {
  switch (notice.kind) {
    case "stricter":
      return notice.terminals
        ? "Stricter agent settings now apply, and running jobs are closed: close this terminal to use the new settings."
        : "Stricter agent settings now apply, and running jobs are closed."
    case "next_session":
      return "New agent settings count from the next agent session."
    case "keep_running":
      return `keep_running ${notice.on ? "on" : "off"} counts after the agent backend restarts: it stops when idle, or with \`yukioshi jobs service remove --yes\`.`
    case "refused":
      return `The agent backend did not take the settings: ${notice.message}. Fix the \`background_agents\` setting in the configuration. The backend keeps its previous settings until then.`
  }
}

/** Whether a notice is a warning (something was refused or closed) rather than information. */
export const isWarningNotice = (notice: SettingsNotice): boolean => notice.kind === "stricter" || notice.kind === "refused"
