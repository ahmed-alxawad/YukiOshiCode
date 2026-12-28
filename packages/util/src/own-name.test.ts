import { expect, test } from "bun:test"
import { OwnName } from "./own-name.js"

test("reads ids from before 0.5.2 as the current ones", () => {
  expect(OwnName.current("opencode.goal")).toBe("yukioshi.goal")
  expect(OwnName.current("opencode_session_move")).toBe("yukioshi_session_move")
  expect(OwnName.current("opencode_*")).toBe("yukioshi_*")
  expect(OwnName.current("opencode*")).toBe("yukioshi*")
})

test("leaves the agent, its packages and other names alone", () => {
  for (const name of ["opencode", "opencode-notifier", "my.opencode.plugin", "*"]) expect(OwnName.current(name)).toBe(name)
})

test("reads the tools of a saved program", () => {
  expect(OwnName.currentProgram("await tools.opencode.session.move({})")).toBe("await tools.yukioshi.session.move({})")
  expect(OwnName.currentProgram("mytools.opencodex.run()")).toBe("mytools.opencodex.run()")
})

test("keeps a plugin's stored data where it was", () => {
  expect(OwnName.stored("yukioshi.goal")).toBe("opencode.goal")
  expect(OwnName.stored("someone.plugin")).toBe("someone.plugin")
})
