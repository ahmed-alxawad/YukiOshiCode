import { describe, expect, test } from "bun:test"
import { hostEnvironment } from "../src/host-env"

describe("hostEnvironment", () => {
  test("gives the helper the host variables but not YukiOshi's own secrets", () => {
    const env = hostEnvironment({ PATH: "/usr/bin", YUKIOSHI_PASSWORD: "lease", YUKIOSHI_SSH_ASKPASS_TOKEN: "t" }, "linux")
    expect(env).toEqual({ PATH: "/usr/bin" })
  })

  test("on Windows the names match in any case", () => {
    const env = hostEnvironment({ Path: "C:\\bin", yukioshi_password: "lease" }, "win32")
    expect(env).toEqual({ Path: "C:\\bin" })
  })
})
