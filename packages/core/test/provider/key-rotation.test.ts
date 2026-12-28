import { describe, expect, test } from "bun:test"
import { KeyRotation } from "../../src/provider/key-rotation.js"

function server(okKey: string, status = 429) {
  const seen: string[] = []
  const fetch = async (input: string | URL | Request, init?: RequestInit) => {
    const url = input instanceof Request ? input.url : typeof input === "string" ? input : input.href
    const headers = new Headers(input instanceof Request ? input.headers : init?.headers)
    const auth = headers.get("authorization") ?? ""
    const key = auth || new URL(url).searchParams.get("key") || ""
    seen.push(key)
    const ok = auth.endsWith(okKey) || url.includes(`key=${okKey}`)
    return new Response(ok ? "ok" : "limited", { status: ok ? 200 : status })
  }
  return { seen, fetch }
}

describe("KeyRotation", () => {
  test.each([401, 402, 403, 429])("retries a %i response with the next key", async (status) => {
    const api = server("key-two", status)
    const rotation = KeyRotation.rotate(["key-one", "key-two"], api.fetch)
    const response = await rotation.fetch("https://api.test/v1", {
      method: "POST",
      headers: { authorization: "Bearer key-one" },
      body: "{}",
    })
    expect(response.status).toBe(200)
    expect(api.seen).toEqual(["Bearer key-one", "Bearer key-two"])
    expect(rotation.active()).toBe(1)

    await rotation.fetch("https://api.test/v1", { headers: { authorization: "Bearer key-one" }, body: "{}" })
    expect(api.seen.at(-1)).toBe("Bearer key-two")
  })

  test("swaps only complete keys passed in query parameters", async () => {
    const api = server("key-two", 403)
    const rotation = KeyRotation.rotate(["key-one", "key-two"], api.fetch)
    const response = await rotation.fetch("https://api.test/v1?key=key-one&other=key-one-suffix", { body: "{}" })
    expect(response.status).toBe(200)
    expect(api.seen).toEqual(["key-one", "key-two"])
  })

  test("returns the final failure when every key is resting", async () => {
    const api = server("none")
    const rotation = KeyRotation.rotate(["a", "b", "c"], api.fetch)
    const response = await rotation.fetch("https://api.test", { headers: { authorization: "Bearer a" }, body: "{}" })
    expect(response.status).toBe(429)
    expect(api.seen).toEqual(["Bearer a", "Bearer b", "Bearer c"])
  })

  test("does not retry other status codes or streamed bodies", async () => {
    const api = server("b", 500)
    const rotation = KeyRotation.rotate(["a", "b"], api.fetch)
    expect((await rotation.fetch("https://api.test", { headers: { authorization: "Bearer a" } })).status).toBe(500)
    expect(api.seen).toEqual(["Bearer a"])

    const limited = server("b")
    const streaming = KeyRotation.rotate(["a", "b"], limited.fetch)
    const body = new ReadableStream({ start: (controller) => controller.close() })
    const response = await streaming.fetch("https://api.test", { headers: { authorization: "Bearer a" }, body })
    expect(response.status).toBe(429)
    expect(limited.seen).toEqual(["Bearer a"])
  })

  test("preserves Request fields and does not replay a Request body", async () => {
    const seen: Array<{ method: string; url: string; body: string }> = []
    const base = async (input: string | URL | Request, init?: RequestInit) => {
      const request = input instanceof Request ? input : new Request(String(input), init)
      seen.push({ method: request.method, url: request.url, body: await request.text() })
      return new Response("limited", { status: 429 })
    }
    const rotation = KeyRotation.rotate(["a", "b"], base)
    const response = await rotation.fetch(
      new Request("https://api.test/v1?key=a", {
        method: "POST",
        headers: { authorization: "Bearer a" },
        body: "payload",
      }),
    )
    expect(response.status).toBe(429)
    expect(seen).toEqual([{ method: "POST", url: "https://api.test/v1?key=a", body: "payload" }])
    expect(rotation.active()).toBe(0)
  })

  test("retries a bodyless Request with its method and headers intact", async () => {
    const api = server("key-two", 403)
    const rotation = KeyRotation.rotate(["key-one", "key-two"], api.fetch)
    const response = await rotation.fetch(
      new Request("https://api.test/v1", { method: "POST", headers: { authorization: "Bearer key-one" } }),
    )
    expect(response.status).toBe(200)
    expect(api.seen).toEqual(["Bearer key-one", "Bearer key-two"])
  })

  test("honors retry-after and makes a rested key available again", async () => {
    let clock = 0
    const seen: string[] = []
    const base = async (input: string | URL | Request, init?: RequestInit) => {
      const request = input instanceof Request ? input : new Request(String(input), init)
      const key = request.headers.get("authorization") ?? ""
      seen.push(key)
      if (key === "Bearer a" && seen.filter((item) => item === "Bearer a").length > 1) return new Response("ok")
      const retryAfter = key === "Bearer a" ? "5" : "10"
      return new Response("limited", { status: 429, headers: { "retry-after": retryAfter } })
    }
    const rotation = KeyRotation.rotate(["a", "b"], base, () => clock)
    expect(KeyRotation.restMs(new Response("", { headers: { "retry-after": "5" } }))).toBe(5_000)
    expect(KeyRotation.restMs(new Response(""))).toBe(60_000)
    await rotation.fetch("https://api.test", { headers: { authorization: "Bearer a" }, body: "{}" })
    expect(seen).toEqual(["Bearer a", "Bearer b"])

    clock = 5_000
    expect((await rotation.fetch("https://api.test", { headers: { authorization: "Bearer a" }, body: "{}" })).status).toBe(200)
    expect(seen).toEqual(["Bearer a", "Bearer b", "Bearer b", "Bearer a"])
  })

  test("rejects an empty key list", () => {
    expect(() => KeyRotation.rotate([], async () => new Response())).toThrow("at least one API key")
  })
})
