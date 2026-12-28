import { describe, expect, test } from "bun:test"
import { redactConfig } from "../src/commands/handlers/debug/redact"
import { scrub } from "../src/backup/secrets"

const config = {
  webhooks: [
    {
      url: "https://hooks.example.test/yuki",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json",
        "User-Agent": "yukioshi/1",
        "X-Team-Route": "platform-alerts",
        "X-Channel-Id": "C12345",
      },
    },
  ],
}

describe("webhook header values in debug output", () => {
  test("every header value is masked except content-type, accept and user-agent", () => {
    const out = redactConfig(config) as typeof config
    const headers = out.webhooks[0]!.headers
    expect(headers["Content-Type"]).toBe("application/json")
    expect(headers.Accept).toBe("application/json")
    expect(headers["User-Agent"]).toBe("yukioshi/1")
    expect(headers["X-Team-Route"]).toBe("***")
    expect(headers["X-Channel-Id"]).toBe("***")
  })
})

describe("webhook header values in backups", () => {
  test("header values are masked, plain headers kept", () => {
    const out = scrub(config).value as typeof config
    const headers = out.webhooks[0]!.headers
    expect(headers.Accept).toBe("application/json")
    expect(headers["X-Team-Route"]).not.toBe("platform-alerts")
    expect(headers["X-Channel-Id"]).not.toBe("C12345")
  })
})
