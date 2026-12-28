import { describe, expect, test } from "bun:test"
import type { Browser } from "@yukioshi/core/browser-control/client"
import { Sessions } from "@yukioshi/core/tool/plugin/browser-control"

// A stand-in browser that only keeps grants and records whether it was stopped.
function stub() {
  const granted = new Set<string>()
  return {
    granted: (host: string, port: number) => granted.has(`${host}:${port}`),
    grant: async (host: string, port: number) => void granted.add(`${host}:${port}`),
    dispose: async () => {},
  } as unknown as Browser
}

describe("browser control sessions", () => {
  test("one browser per session, and a grant in one session is not a grant in another", async () => {
    const sessions = new Sessions(stub)
    const a = sessions.of("session-a")
    const b = sessions.of("session-b")
    expect(sessions.of("session-a")).toBe(a)
    expect(a).not.toBe(b)
    await a.grant("example.com", 443)
    expect(a.granted("example.com", 443)).toBe(true)
    expect(b.granted("example.com", 443)).toBe(false)
  })

  test("stop stops every session's browser and forgets them", async () => {
    const disposed: string[] = []
    let count = 0
    const sessions = new Sessions(() => {
      const id = `browser-${count++}`
      return { granted: () => false, grant: async () => {}, dispose: async () => void disposed.push(id) } as unknown as Browser
    })
    sessions.of("a")
    sessions.of("b")
    await sessions.stop()
    expect(disposed).toEqual(["browser-0", "browser-1"])
    expect(sessions.of("a")).not.toBeUndefined()
  })

  test("a deleted session's browser is disposed, and only that one", async () => {
    const disposed: string[] = []
    let count = 0
    const sessions = new Sessions(() => {
      const id = `browser-${count++}`
      return { granted: () => false, grant: async () => {}, dispose: async () => void disposed.push(id) } as unknown as Browser
    })
    const first = sessions.of("a")
    sessions.of("b")
    await sessions.remove("a")
    expect(disposed).toEqual(["browser-0"])
    expect(sessions.of("a")).not.toBe(first)
    await sessions.remove("missing")
    expect(disposed).toEqual(["browser-0"])
  })
})
