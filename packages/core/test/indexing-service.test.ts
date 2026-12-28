import { describe, expect, test } from "bun:test"
import { describeState } from "@yukioshi/core/indexing/index"

describe("indexing state", () => {
  test("off when the feature is disabled, whatever the provider", () => {
    expect(describeState(false, { configured: true, options: {} } as never).state).toBe("disabled")
  })

  test("standby with the reason when the feature is on but not configured", () => {
    const status = describeState(true, { configured: false, reason: "No API key is set." })
    expect(status.state).toBe("standby")
    expect(status.message).toBe("No API key is set.")
  })

  test("standby until the first code_search call opens the engine", () => {
    const status = describeState(true, { configured: true, options: {} } as never)
    expect(status.state).toBe("standby")
    expect(status.message).toContain("Not started yet")
  })

  test("an error recorded while starting is shown in the status", () => {
    const status_ = { state: "error", message: "embedder refused the key", processedFiles: 0, totalFiles: 0 }
    const open = { engine: { status: () => status_ } } as never
    const status = describeState(true, { configured: true, options: {} } as never, open)
    expect(status.state).toBe("error")
    expect(status.message).toBe("embedder refused the key")
  })
})
