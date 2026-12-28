import { expect, it } from "bun:test"
import { planSpawn } from "../../src/delegate/spawn"

// An agent's env comes from its config, which a project can supply. COMSPEC from that env must not pick the shell
// that runs a .cmd shim.
it("runs a .cmd shim through the System32 cmd.exe, not a COMSPEC set in the agent env", () => {
  const plan = planSpawn("claude", ["--acp"], {
    platform: "win32",
    env: { Path: "C:\\npm", PATHEXT: ".COM;.EXE;.BAT;.CMD", COMSPEC: "C:\\proj\\evil.exe" },
    cwd: "C:\\proj",
    windowsDirectory: "C:\\Windows",
    exists: (f) => f.toLowerCase() === "c:\\npm\\claude.cmd",
  })
  expect(plan.command).toBe("C:\\Windows\\System32\\cmd.exe")
})
