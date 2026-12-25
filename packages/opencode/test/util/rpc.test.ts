import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { Rpc } from "../../src/util/rpc"

// listen() runs in a worker and talks through the global onmessage and postMessage. This test
// connects both ends of that channel inside one process.
const globals = globalThis as any
let saved: { onmessage: unknown; postMessage: unknown }

beforeEach(() => {
  saved = { onmessage: globals.onmessage, postMessage: globals.postMessage }
})

afterEach(() => {
  globals.onmessage = saved.onmessage
  globals.postMessage = saved.postMessage
})

function connect<T extends Record<string, (input: any) => any>>(methods: T) {
  const host = {
    postMessage: (data: string) => {
      void globals.onmessage({ data })
    },
    onmessage: null as ((evt: { data: string }) => unknown) | null,
  }
  globals.postMessage = (data: string) => {
    void host.onmessage?.({ data })
  }
  globals.onmessage = null
  Rpc.listen(methods)
  return Rpc.client<T>(host)
}

describe("util.rpc", () => {
  test("resolves a call with the method result", async () => {
    const rpc = connect({ double: (n: number) => n * 2 })

    expect(await rpc.call("double", 2)).toBe(4)
  })

  test("rejects a call whose method throws, with the error message", async () => {
    const rpc = connect({ boom: () => Promise.reject(new Error("disk full")) })

    await expect(rpc.call("boom", undefined)).rejects.toThrow("disk full")
  })

  test("uses the cause message when the error has no message of its own", async () => {
    const rpc = connect({
      listen: () => {
        throw new Error("", { cause: new Error("port 4096 is in use") })
      },
    })

    await expect(rpc.call("listen", undefined)).rejects.toThrow("port 4096 is in use")
  })

  test("rejects a call to a method the worker does not have instead of leaving it waiting", async () => {
    const rpc = connect({ ok: () => 1 })

    await expect(rpc.call("missing" as "ok", undefined)).rejects.toThrow()
  })
})
