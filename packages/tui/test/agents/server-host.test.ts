import { expect, test } from "bun:test"
import { serverAgentHost } from "../../src/agents/server-host"

test("a program the server does not have is left out of the options", async () => {
  const protection = { sandbox: true, requireAgentSandbox: false, allowHosts: [], envKeep: {}, vm: { engine: "off" } }
  const settings = { enabled: true, ...protection, programs: {}, program: null, embedded: null }
  const host = serverAgentHost({ url: "http://127.0.0.1:1" }, "/project", async () => Response.json({ data: settings }))
  const options = await host.backend()
  expect("program" in options).toBe(false)
  expect("embedded" in options).toBe(false)
})
