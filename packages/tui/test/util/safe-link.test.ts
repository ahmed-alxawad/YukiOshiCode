import { expect, test } from "bun:test"
import { safeHyperlink } from "../../src/util/safe-link"

test("only web and mail links without control characters become terminal hyperlinks", () => {
  expect(safeHyperlink("https://example.com/a?b=1")).toBe(true)
  expect(safeHyperlink("mailto:a@example.com")).toBe(true)
  expect(safeHyperlink("file:///etc/passwd")).toBe(false)
  expect(safeHyperlink("javascript:alert(1)")).toBe(false)
  expect(safeHyperlink("https://example.com/\u001b]8;;x\u0007")).toBe(false)
})
