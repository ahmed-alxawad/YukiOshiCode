import { expect, test } from "bun:test"
import { EOL } from "node:os"
import { format, type Item } from "../src/commands/handlers/plugin/inventory"

// A package name is text from outside (a plugin's own id, or a configured spec): it must not reach the terminal raw.
const BAD = "evil\u001b[2J\u001b]52;c;eA==\u0007\nfake line"

test("plugin check output prints package names without control characters", () => {
  const items: Item[] = [{ runtime: "TUI", target: BAD, name: BAD, outdated: true }]
  const output = format(items)
  // Row breaks are the output itself (os.EOL: CRLF on Windows); only the characters inside a name are checked.
  const rows = output.split(EOL)
  expect(rows).toHaveLength(2)
  for (const row of rows) expect(row).not.toMatch(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/)
  expect(output).toContain("\\x1b")
})
