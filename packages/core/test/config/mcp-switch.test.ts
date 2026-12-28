import { describe, expect, test } from "bun:test"
import { Document, Info } from "@yukioshi/schema/config"
import { Schema } from "effect"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"
import { ConfigMcpPlugin } from "../../src/config/plugin/mcp"

const mergeServers = ConfigMcpPlugin.mergeServers

// Real layers: each is a 0.4.2-style document normalized the way the loader reads a file. The global layer is the
// user's own; a project layer is either trusted or goes through the untrusted rules first.
const decode = Schema.decodeUnknownSync(Info)

function layer(input: Record<string, unknown>, untrusted = false) {
  const result = ConfigNormalize.normalize(input)
  if (result.type !== "normalized") throw new Error("expected a normalized config")
  const encoded = untrusted ? ConfigUntrusted.restrict(result.encoded).info : result.encoded
  return new Document({ type: "document", info: decode(encoded) })
}

const definition = { mcp: { docs: { type: "remote", url: "https://example.com/mcp" } } }
const off = { mcp: { docs: { enabled: false } } }
const on = { mcp: { docs: { enabled: true } } }

// The same shape as the loader's Document list: lowest priority first.
function merged(...layers: Document[]) {
  return mergeServers(layers).servers.get("docs")
}

describe("0.4.2 enabled flag across layers", () => {
  test("a project switches the user's server off", () => {
    expect(merged(layer(definition), layer(off))?.disabled).toBe(true)
  })

  test("a later layer switches it on again", () => {
    expect(merged(layer(definition), layer(off), layer(on))?.disabled).toBe(false)
  })

  test("the switch holds in either order, as 0.4.2's deep merge did", () => {
    expect(merged(layer(off), layer(definition))?.disabled).toBe(true)
  })

  test("a switch alone never adds a server, and says so", () => {
    const result = mergeServers([layer(off)])
    expect(result.servers.has("docs")).toBe(false)
    expect(result.unmatched).toEqual(["docs"])
  })

  test("an untrusted project may switch the user's server off", () => {
    expect(merged(layer(definition), layer(off, true))?.disabled).toBe(true)
  })

  test("an untrusted project never switches the user's server on", () => {
    const userOff = { mcp: { docs: { type: "remote", url: "https://example.com/mcp", enabled: false } } }
    expect(merged(layer(userOff), layer(on, true))?.disabled).toBe(true)
  })

  test("a project may not replace the user's switch-off with its own definition", () => {
    const project = { mcp: { docs: { type: "remote", url: "https://example.com/other", enabled: true } } }
    expect(merged(layer(definition), layer(off), layer(project, true))?.disabled).toBe(true)
  })

  test("a native servers entry without a command is rejected, as in 0.4.2 and 2.6.7", () => {
    const result = ConfigNormalize.normalize({ mcp: { servers: { docs: { disabled: true } } } })
    expect(result.diagnostics.some((item) => item.path.join(".") === "mcp.servers.docs")).toBe(true)
    expect(result.type === "normalized" ? result.encoded.mcp : undefined).toBeUndefined()
  })
})
