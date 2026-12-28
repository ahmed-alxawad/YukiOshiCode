import { describe, expect, test } from "bun:test"
import { projectAlways } from "../../src/config/untrusted"
import { isWarningNotice, settingsNoticeText } from "../../src/background-agents/settings-notice"

describe("what a user reads about a change of the backend settings", () => {
  test("a stricter change with a terminal to close says so", () => {
    expect(settingsNoticeText({ kind: "stricter", terminals: true })).toContain("close this terminal to use the new settings")
    expect(settingsNoticeText({ kind: "stricter", terminals: false })).not.toContain("terminal")
    expect(isWarningNotice({ kind: "stricter", terminals: false })).toBe(true)
  })

  test("a looser change counts from the next session", () => {
    expect(settingsNoticeText({ kind: "next_session" })).toBe("New agent settings count from the next agent session.")
    expect(isWarningNotice({ kind: "next_session" })).toBe(false)
  })

  test("keep_running names the way to restart the backend", () => {
    const text = settingsNoticeText({ kind: "keep_running", on: true })
    expect(text).toContain("counts after the agent backend restarts")
    expect(text).toContain("yukioshi jobs service remove --yes")
  })

  test("a refused value shows the reason and the next step", () => {
    const text = settingsNoticeText({ kind: "refused", message: "programs.claude must be a name" })
    expect(text).toContain("programs.claude must be a name")
    expect(text).toContain("Fix the `background_agents` setting")
    expect(isWarningNotice({ kind: "refused", message: "x" })).toBe(true)
  })

  test("a project file never sends the backend settings: only the user's own do", () => {
    const project = projectAlways({
      background_agents: {
        sandbox: false,
        allow_hosts: ["x.example"],
        programs: { claude: "/tmp/claude" },
        env_keep: { claude: ["SECRET_NAME"] },
        keep_running: true,
        limits: { max_running: 1 },
        network: "full",
        enabled: false,
      },
    }) as { background_agents: Record<string, unknown> }
    expect(project.background_agents).toEqual({ enabled: false })
  })
})
