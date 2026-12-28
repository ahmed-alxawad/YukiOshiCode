// The notice about a sandbox that cannot start only ever suggests installing the package. It never
// suggests a command that lowers the protection of the whole system.
import { afterEach, describe, expect, test } from "bun:test"
import { fix, unavailableNotice } from "../src/policy"

const saved = process.env.YUKIOSHI_SANDBOX_BWRAP_PATH
afterEach(() => {
  if (saved === undefined) delete process.env.YUKIOSHI_SANDBOX_BWRAP_PATH
  else process.env.YUKIOSHI_SANDBOX_BWRAP_PATH = saved
})

describe("notice on Linux", () => {
  test("without bubblewrap it says how to install it", () => {
    process.env.YUKIOSHI_SANDBOX_BWRAP_PATH = "/nonexistent/bwrap"
    expect(fix("linux")).toMatch(/^sudo (apt|dnf|pacman|zypper) /)
    expect(unavailableNotice("no bwrap", "linux")).toContain("bubblewrap")
  })

  test("with bubblewrap installed it explains the system setting and suggests no command", () => {
    process.env.YUKIOSHI_SANDBOX_BWRAP_PATH = process.execPath
    expect(fix("linux")).toBeUndefined()
    const notice = unavailableNotice("setting up uid map: Permission denied", "linux")
    expect(notice).toContain("user namespaces")
    expect(notice).not.toMatch(/sudo|sysctl|=0/)
  })
})
