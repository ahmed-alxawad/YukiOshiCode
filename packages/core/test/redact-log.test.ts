import { describe, expect, test } from "bun:test"
import path from "node:path"
import { RedactLog } from "../src/redact-log"

const global = path.resolve("/tmp/yc-global-config")
const doc = (file: string, info: Record<string, unknown>) => ({ type: "document", path: file, info }) as never
const ghp = "ghp_123456789012345678901234567890123456"

describe("RedactLog", () => {
  test("masks a token in a log line by default", () => {
    expect(RedactLog.scrub(`level=INFO token=${ghp}`)).not.toContain(ghp)
  })

  test("reads redact from the global config only", () => {
    const settings = RedactLog.settings(
      [
        doc(path.join(global, "yukioshi.json"), { redact: { enabled: false } }),
        doc(path.join(process.cwd(), "yukioshi.json"), { redact: { enabled: true, allow: ["x"] } }),
      ],
      global,
    )
    expect(settings).toEqual({ enabled: false })
  })

  test("a project file cannot turn log masking off", () => {
    const settings = RedactLog.settings(
      [doc(path.join(process.cwd(), "yukioshi.json"), { redact: { enabled: false } })],
      global,
    )
    expect(settings).toBeUndefined()
  })
})
