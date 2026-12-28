import { describe, expect, test } from "bun:test"
import { saveText } from "../../src/tool/plugin/memory"

describe("memory_save masks secrets before it writes them", () => {
  test("a provider key in the saved text is replaced, the rest of the text is kept", () => {
    const text = saveText("Deploy with key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789 on staging")
    expect(text).not.toContain("sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789")
    expect(text).toContain("Deploy with key")
    expect(text).toContain("on staging")
  })

  test("text without secrets is trimmed and otherwise unchanged", () => {
    expect(saveText("  Tests run with bun test.  ")).toBe("Tests run with bun test.")
  })
})
