import { expect, mock, test } from "bun:test"
import { Effect } from "effect"

const calls: unknown[] = []
mock.module("bonjour-service", () => ({
  Bonjour: class {
    publish(service: unknown) {
      calls.push(service)
      return { on() {} }
    }
    unpublishAll() {
      calls.push("unpublished")
    }
    destroy() {}
  },
}))

const { Mdns } = await import("../src/services/mdns")
const run = (hostname: string, domain?: string) =>
  Effect.runPromise(Effect.scoped(Mdns.publish({ hostname, port: 4096, domain })))

test("a loopback server is not announced", async () => {
  await run("127.0.0.1")
  expect(calls).toEqual([])
})

test("announces a network server under its domain and takes it back", async () => {
  await run("0.0.0.0", "me.local")
  expect(calls).toEqual([expect.objectContaining({ host: "me.local", port: 4096 }), "unpublished"])
})
