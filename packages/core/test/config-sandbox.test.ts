import { describe, expect, test } from "bun:test"
import { Config } from "@yukioshi/core/config"

const document = (file: string, sandbox: object) =>
  new Config.Document({ type: "document", path: file, info: new Config.Info({ sandbox }) })

describe("sandbox settings of the config files", () => {
  test("a project file can only make the sandbox stricter", () => {
    const loose = document("/work/yukioshi.json", { enabled: false, network: "allow", writablePaths: ["/"] })
    expect(Config.sandbox([loose], "/home/u/.config/yukioshi")).toBeUndefined()
    const strict = document("/work/yukioshi.json", { enabled: true, network: "deny" })
    const own = document("/home/u/.config/yukioshi/yukioshi.json", { enabled: false, writablePaths: ["/x"] })
    expect(Config.sandbox([own, strict], "/home/u/.config/yukioshi")).toEqual({
      enabled: true,
      network: "deny",
      writablePaths: ["/x"],
    })
  })
})
