import { expect, test } from "bun:test"
import { isAllowedCorsOrigin, isAllowedHost, isAllowedRequestOrigin, isLoopbackBind } from "../src/cors"

test("custom origins extend the defaults without allowing other origins", () => {
  const options = { cors: ["http://192.168.1.10:3001", "https://example.com"] }
  expect(isAllowedCorsOrigin("http://192.168.1.10:3001")).toBe(false)
  expect(isAllowedCorsOrigin("http://192.168.1.10:3001", options)).toBe(true)
  expect(isAllowedCorsOrigin("https://example.com", options)).toBe(true)
  expect(isAllowedCorsOrigin("http://localhost:3001", options)).toBe(true)
  expect(isAllowedCorsOrigin("https://app.yukioshi.com", options)).toBe(true)
  expect(isAllowedCorsOrigin("https://app.preview.yukioshi.com", options)).toBe(true)
  expect(isAllowedCorsOrigin("https://yukioshi.com.evil.test", options)).toBe(false)
  expect(isAllowedCorsOrigin(undefined, options)).toBe(true)
  expect(isAllowedCorsOrigin("http://192.168.1.10:3002", options)).toBe(false)
  expect(isAllowedCorsOrigin("https://example.com.evil.test", options)).toBe(false)
  expect(isAllowedCorsOrigin("http://example.com", options)).toBe(false)
  expect(isAllowedCorsOrigin("null", options)).toBe(false)
})

test("PTY origin checks use the same allowlist and retain same-host access", () => {
  const options = { cors: ["http://192.168.1.10:3001"] }
  expect(isAllowedRequestOrigin("http://192.168.1.10:3001", "192.168.1.10:1029")).toBe(false)
  expect(isAllowedRequestOrigin("http://192.168.1.10:3001", "192.168.1.10:1029", options)).toBe(true)
  expect(isAllowedRequestOrigin("http://192.168.1.10:1029", "192.168.1.10:1029", options)).toBe(true)
  expect(isAllowedRequestOrigin("http://192.168.1.10:3002", "192.168.1.10:1029", options)).toBe(false)
})

test("loopback host checks allow local names and IP literals, plus configured origins", () => {
  const options = { cors: ["https://editor.example.com:3000"] }
  expect(isLoopbackBind(undefined)).toBe(false)
  expect(isLoopbackBind("localhost")).toBe(true)
  expect(isLoopbackBind("127.0.0.1")).toBe(true)
  expect(isLoopbackBind("127.255.255.255")).toBe(true)
  expect(isLoopbackBind("192.168.1.10")).toBe(false)
  expect(isLoopbackBind("127.0.256.1")).toBe(false)

  expect(isAllowedHost(undefined)).toBe(true)
  expect(isAllowedHost("localhost:3000")).toBe(true)
  expect(isAllowedHost("project.localhost:3000")).toBe(true)
  expect(isAllowedHost("127.0.0.1:3000")).toBe(true)
  expect(isAllowedHost("[::1]:3000")).toBe(true)
  expect(isAllowedHost("editor.example.com:3000", options)).toBe(true)
  expect(isAllowedHost("attacker.example")).toBe(false)
  expect(isAllowedHost("attacker.example@localhost")).toBe(false)
  expect(isAllowedHost("attacker.example/path")).toBe(false)
})
