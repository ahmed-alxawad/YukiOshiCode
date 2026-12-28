import { describe, expect, test } from "bun:test"
import { Schema } from "effect"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { Info } from "@yukioshi/schema/config"

const options = { errors: "all", onExcessProperty: "ignore" } as const

function normalized(input: unknown): Record<string, any> {
  const result = ConfigNormalize.normalize(input)
  expect(result.type).toBe("normalized")
  if (result.type !== "normalized") throw new Error("expected normalized config")
  return result.encoded
}

describe("legacy shell backend and MCP env in 0.4.2 files", () => {
  test("a shell object becomes shell_options and the shell program stays a string", () => {
    const encoded = normalized({ shell: { backend: "docker", docker: { image: "alpine" } } })
    expect(encoded.shell_options).toEqual({ backend: "docker", docker: { image: "alpine" } })
    expect(encoded.shell).toBeUndefined()
    expect(() => Schema.decodeUnknownSync(Info, options)(encoded)).not.toThrow()

    expect(normalized({ shell: "/bin/zsh" }).shell).toBe("/bin/zsh")
  })

  test("a native shell_options value wins over the legacy shell object", () => {
    const encoded = normalized({
      shell: { backend: "docker", docker: { image: "alpine" } },
      shell_options: { backend: "local" },
    })
    expect(encoded.shell_options.backend).toBe("local")
  })

  test("env on a legacy local MCP server is a second name of environment, environment wins", () => {
    const encoded = normalized({
      mcp: {
        docs: {
          type: "local",
          command: ["docs-mcp"],
          env: { A: "1", SHARED: "alias" },
          environment: { B: "2", SHARED: "canonical" },
        },
      },
    })
    expect(encoded.mcp.servers.docs.environment).toEqual({ A: "1", B: "2", SHARED: "canonical" })
    expect(() => Schema.decodeUnknownSync(Info, options)(encoded)).not.toThrow()
  })

  test("env on a native MCP server is accepted the same way", () => {
    const encoded = normalized({ mcp: { servers: { docs: { type: "local", command: ["docs-mcp"], env: { A: "1" } } } } })
    expect(encoded.mcp.servers.docs.environment).toEqual({ A: "1" })
  })
})
