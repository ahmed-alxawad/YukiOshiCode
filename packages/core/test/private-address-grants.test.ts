import { describe, expect, test } from "bun:test"
import path from "node:path"
import { AbsolutePath } from "../src/schema"
import * as PrivateAddress from "../src/private-address"
import { ConfigMCP } from "@yukioshi/schema/config/mcp"
import { Document, Info } from "@yukioshi/schema/config"

const configDirectory = path.resolve("/tmp/yukioshi-global")
const globalDocument = (info: Info) =>
  new Document({ type: "document", path: AbsolutePath.make(path.join(configDirectory, "yukioshi.json")), info })
const remote = (url: string, allow?: boolean) =>
  new ConfigMCP.Remote({ type: "remote", url, ...(allow === undefined ? {} : { allow_private_address: allow }) })

describe("private network grants", () => {
  test("a remote server opts in only in the user-global config, and only for its own URL", () => {
    const entries = [
      globalDocument(
        new Info({
          mcp: new ConfigMCP.Info({ servers: { admin: remote("http://127.0.0.1:8080/mcp", true) } }),
        }),
      ),
    ]
    expect(PrivateAddress.globalServerAllowsPrivate(entries, configDirectory, "admin", "http://127.0.0.1:8080/mcp")).toBe(
      true,
    )
    expect(PrivateAddress.globalServerAllowsPrivate(entries, configDirectory, "admin", "http://127.0.0.1:9999/mcp")).toBe(
      false,
    )
    expect(PrivateAddress.globalServerAllowsPrivate(entries, configDirectory, "other", "http://127.0.0.1:8080/mcp")).toBe(
      false,
    )
  })

  test("a server without the opt-in keeps the block, and webfetch's setting covers every server", () => {
    const entries = [globalDocument(new Info({ mcp: new ConfigMCP.Info({ servers: { admin: remote("http://10.0.0.5/") } }) }))]
    expect(PrivateAddress.mcpGrant(entries, configDirectory)("admin", "http://10.0.0.5/")).toBe(false)

    const allowed = [globalDocument(new Info({ webfetch: { allow_private: true } }))]
    expect(PrivateAddress.mcpGrant(allowed, configDirectory)("admin", "http://10.0.0.5/")).toBe(true)
  })

  test("a project's own config can not grant private access", () => {
    const project = new Document({
      type: "document",
      path: AbsolutePath.make(path.join(configDirectory, "project", "yukioshi.json")),
      info: new Info({ webfetch: { allow_private: true } }),
    })
    expect(PrivateAddress.allowsPrivate([project], configDirectory)).toBe(false)
  })

  test.each([
    ["http://example.com/mcp", true],
    ["http://10.0.0.5/mcp", true],
    ["https://example.com/mcp", false],
    ["http://localhost:8080/mcp", false],
    ["http://127.0.0.1:8080/mcp", false],
    ["http://[::1]:8080/mcp", false],
    ["not a url", false],
  ])("cleartext check for %s is %p", (url, cleartext) => {
    expect(PrivateAddress.isCleartextRemote(url)).toBe(cleartext)
  })
})

describe("remote MCP redirects", () => {
  const publicAddress = [{ address: "93.184.216.34", family: 4 as const }]
  const loopbackAddress = [{ address: "127.0.0.1", family: 4 as const }]

  test("the private-address opt-in does not let a redirect leave the origin", async () => {
    const contacted: string[] = []
    const base = (async (input: Parameters<typeof fetch>[0]) => {
      contacted.push(String(input))
      return new Response(null, { status: 307, headers: { location: "http://other.test/mcp" } })
    }) as typeof fetch
    const guarded = PrivateAddress.remoteMcpFetch(base, undefined, { allowPrivate: true })
    await expect(guarded("http://127.0.0.1:9/mcp")).rejects.toThrow("different origin")
    expect(contacted).toEqual(["http://127.0.0.1:9/mcp"])
    await expect(guarded("file:///etc/passwd")).rejects.toThrow("http://")
  })

  test("a host that resolves to a private address on a later hop is not contacted", async () => {
    const contacted: string[] = []
    const base = (async (input: Parameters<typeof fetch>[0]) => {
      contacted.push(String(input))
      return new Response(null, { status: 302, headers: { location: "https://public.test/again" } })
    }) as typeof fetch
    let lookups = 0
    const resolver = async () => (++lookups === 1 ? publicAddress : loopbackAddress)

    const guarded = PrivateAddress.remoteMcpFetch(base, resolver)
    await expect(guarded("https://public.test/mcp")).rejects.toThrow("not contacted")
    expect(contacted).toEqual(["https://public.test/mcp"])
  })

  test("a redirect to another origin is refused", async () => {
    const base = (async () =>
      new Response(null, { status: 302, headers: { location: "https://other.test/mcp" } })) as unknown as typeof fetch
    const guarded = PrivateAddress.remoteMcpFetch(base, async () => publicAddress)
    await expect(guarded("https://public.test/mcp")).rejects.toThrow("different origin")
  })
})
