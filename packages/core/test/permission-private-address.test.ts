import { describe, expect, test } from "bun:test"
import * as PrivateAddress from "../src/permission/private-address.js"

describe("private address classification", () => {
  test.each([
    ["0.0.0.0", "unspecified"],
    ["127.0.0.1", "loopback"],
    ["169.254.169.254", "link-local"],
    ["10.0.0.1", "private"],
    ["172.16.0.1", "private"],
    ["192.168.1.1", "private"],
    ["100.64.0.1", "shared"],
    ["224.0.0.1", "multicast"],
    ["::", "unspecified"],
    ["::1", "loopback"],
    ["fe80::1", "link-local"],
    ["fc00::1", "private"],
    ["::ffff:127.0.0.1", "IPv4-mapped"],
  ])("marks %s as %s", (address, reason) => {
    expect(PrivateAddress.privateAddressReason(address)).toContain(reason)
  })

  test.each(["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"])("leaves public address %s unblocked", (address) => {
    expect(PrivateAddress.privateAddressReason(address)).toBeUndefined()
  })

  test("rejects an invalid IP address instead of treating it as public", () => {
    expect(PrivateAddress.privateAddressReason("127.0.0.999")).toBeDefined()
  })
})

describe("private address refusal", () => {
  test("names the request and the setting that allows it", () => {
    const text = PrivateAddress.refusalText("webfetch", ["http://127.0.0.1/"])
    expect(text).toContain("webfetch of http://127.0.0.1/ was refused")
    expect(text).toContain('"webfetch": { "allow_private": true }')
  })
})
