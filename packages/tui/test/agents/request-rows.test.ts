import { expect, test } from "bun:test"
import { requestRows } from "../../src/agents/dialog-jobs"

test("the command of a command request is named a command, not a file", () => {
  const rows = requestRows({ id: "r1", action: "command", target: "rm -rf build", targets: null, options: [] } as never)
  expect(rows).toContain("Command:")
  expect(rows.join("\n")).not.toContain("Files")
})
