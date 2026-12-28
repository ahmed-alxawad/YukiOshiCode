import { expect, test } from "bun:test"
import { getVerificationColor } from "../src/component/verification"

const colors = { muted: "muted", success: "success", error: "error", warning: "warning" } as never

test("the verification badge colours each status", () => {
  expect(getVerificationColor("VERIFIED", colors)).toBe("success" as never)
  expect(getVerificationColor("FAILED", colors)).toBe("error" as never)
  expect(getVerificationColor("PARTIALLY_VERIFIED", colors)).toBe("warning" as never)
  expect(getVerificationColor("SKIPPED_BY_USER", colors)).toBe("muted" as never)
  expect(getVerificationColor("UNAVAILABLE", colors)).toBe("muted" as never)
})
