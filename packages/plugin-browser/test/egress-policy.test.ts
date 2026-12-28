import { describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { EgressPolicy } from "../src/egress-policy.js"

describe("EgressPolicy protection and dev loopback support", () => {
  test("blocks cloud metadata, link-local, unspecified, multicast, and IPv4-mapped/NAT64/6to4 bypasses", () => {
    const policy = EgressPolicy.makePolicy({ allowPrivateLan: true })
    const blocked = [
      ["169.254.169.254", 80, "169.254.169.254"],
      ["169.254.170.2", 80, "169.254.170.2"],
      ["100.100.100.200", 80, "100.100.100.200"],
      ["metadata.google.internal", 80, "169.254.169.254"],
      ["metadata.goog", 80, "1.1.1.1"],
      ["fd00:ec2::254", 80, "fd00:ec2::254"],
      ["fe80::1", 80, "fe80::1"],
      ["::ffff:169.254.169.254", 80, "::ffff:169.254.169.254"],
      ["64:ff9b::169.254.169.254", 80, "64:ff9b::169.254.169.254"],
      ["64:ff9b:1:cafe::1", 80, "64:ff9b:1:cafe::1"],
      ["64:ff9b:1::169.254.169.254", 80, "64:ff9b:1::169.254.169.254"],
      ["100::1", 80, "100::1"],
      ["2002:a9fe:a9fe::1", 80, "2002:a9fe:a9fe::1"],
      ["0.0.0.0", 80, "0.0.0.0"],
      ["::", 80, "::"],
      ["224.0.0.1", 80, "224.0.0.1"],
      ["255.255.255.255", 80, "255.255.255.255"],
    ] as const
    for (const [host, port, ip] of blocked) {
      expect(policy.evaluateAddress(host, port, ip).allowed).toBe(false)
    }
    // Non-standard decimal/hex IPv4 literals resolve and classify as metadata too
    expect(EgressPolicy.parseIpLiteral("2852039166")).toEqual({ address: "169.254.169.254", family: 4 })
    expect(EgressPolicy.parseIpLiteral("0xa9fea9fe")).toEqual({ address: "169.254.169.254", family: 4 })
  })

  test("distinguishes public, loopback, .localhost, and explicitly granted private destinations", () => {
    const policy = EgressPolicy.makePolicy({ reservedLocalPorts: () => new Set([4096]), allowPrivateLan: false })
    const allowed = (name: string, port: number, ip: string) => policy.evaluateAddress(name, port, ip).allowed
    expect(allowed("example.com", 443, "93.184.216.34")).toBe(true)
    // Loopback is refused until the user or an allowed agent opened that host and port in this session.
    expect(allowed("localhost", 5173, "::1")).toBe(false)
    policy.grant("localhost", 5173)
    policy.grant("app.localhost", 24678)
    expect(allowed("localhost", 5173, "::1")).toBe(true)
    expect(allowed("localhost", 5174, "::1")).toBe(false)
    expect(allowed("app.localhost", 24678, "127.0.0.1")).toBe(true)
    expect(allowed("app.localhost", 24678, "::ffff:127.0.0.1")).toBe(true)
    expect(allowed("localhost", 4096, "::1")).toBe(false)
    expect(allowed("localhost", 22, "127.0.0.1")).toBe(false)
    // Arbitrary DNS-only loopback aliases are refused without a grant or unambiguous hosts-file entry
    expect(allowed("127.0.0.1.evil.example", 3001, "127.0.0.1")).toBe(false)
    expect(allowed("preview.example", 5173, "127.0.0.1")).toBe(false)
    // Private LAN remains default-deny unless granted
    expect(allowed("dev.internal", 5173, "192.168.1.50")).toBe(false)
    policy.grant("dev.internal", 5173, [24678])
    expect(allowed("dev.internal", 5173, "192.168.1.50")).toBe(true)
    expect(allowed("dev.internal", 24678, "192.168.1.50")).toBe(true)
    expect(allowed("dev.internal", 9999, "192.168.1.50")).toBe(false)
    expect(() => policy.grant("169.254.169.254", 80)).toThrow(EgressPolicy.EgressDeniedError)
    expect(() => policy.grant("localhost", 4096)).toThrow(EgressPolicy.EgressDeniedError)
    expect(() => policy.grant("dev.internal", 22)).toThrow(EgressPolicy.EgressDeniedError)
  })

  test("enforces direct loopback-only resolution for .localhost even with grants or allowPrivateLan", () => {
    const policy = EgressPolicy.makePolicy({ allowPrivateLan: true })
    policy.grant("evil.localhost", 3001)
    expect(policy.evaluateAddress("evil.localhost", 3001, "93.184.216.34").allowed).toBe(false)
    expect(policy.evaluateAddress("evil.localhost", 3001, "192.168.1.50").allowed).toBe(false)
    expect(policy.evaluateAddress("evil.localhost", 3001, "10.0.0.5").allowed).toBe(false)
    expect(policy.evaluateAddress("evil.localhost", 3001, "64:ff9b::127.0.0.1").allowed).toBe(false)
    expect(policy.evaluateAddress("evil.localhost", 3001, "2002:7f00:1::1").allowed).toBe(false)
    expect(policy.evaluateAddress("evil.localhost", 3001, "127.0.0.1").allowed).toBe(true)
    expect(policy.evaluateAddress("evil.localhost", 3001, "::1").allowed).toBe(true)
  })

  test("strictly parses OS hosts-file loopback entries and rejects transition/nonstandard/conflicting entries", () => {
    const parsed = EgressPolicy.parseHostsLoopbackEntries(
      [
        "\uFEFF# local dev hosts",
        "127.0.0.1\tapp.dev.example  ASSETS.DEV.EXAMPLE. # inline comment",
        "::1 v6.dev.example",
        "::ffff:127.0.0.1 mapped.dev.example",
        "127.0.0.1 conflicted.example",
        "93.184.216.34 conflicted.example",
        "127.0.0.1 metadata.google.internal",
        "192.168.1.50 lan.dev.example",
        "64:ff9b::127.0.0.1 nat64.example",
        "2002:7f00:1::1 sixtofour.example",
        "2130706433 decimal.example",
        "0x7f000001 hex.example",
        "127.1 shorthand.example",
        "::1%lo zoned.example",
      ].join("\r\n"),
    )
    expect(parsed.has("app.dev.example")).toBe(true)
    expect(parsed.has("assets.dev.example")).toBe(true)
    expect(parsed.has("v6.dev.example")).toBe(true)
    expect(parsed.has("mapped.dev.example")).toBe(true)
    expect(parsed.has("conflicted.example")).toBe(false)
    expect(parsed.has("metadata.google.internal")).toBe(false)
    expect(parsed.has("lan.dev.example")).toBe(false)
    expect(parsed.has("nat64.example")).toBe(false)
    expect(parsed.has("sixtofour.example")).toBe(false)
    expect(parsed.has("decimal.example")).toBe(false)
    expect(parsed.has("hex.example")).toBe(false)
    expect(parsed.has("shorthand.example")).toBe(false)
    expect(parsed.has("zoned.example")).toBe(false)
  })

  test("allows unambiguous OS hosts-file loopback aliases on first use while blocking unapproved DNS aliases and reserved ports", async () => {
    const dir = mkdtempSync(path.join(tmpdir(), "opencode-hosts-"))
    const hostsPath = path.join(dir, "hosts")
    writeFileSync(
      hostsPath,
      "127.0.0.1 app.dev.example assets.dev.example\n::1 v6.dev.example\n127.0.0.1 conflicted.example\n93.184.216.34 conflicted.example\n",
    )
    try {
      const policy = EgressPolicy.makePolicy({
        reservedLocalPorts: () => new Set([4096]),
        hostsFilePath: hostsPath,
        resolve: async (host) =>
          host === "v6.dev.example" ? [{ address: "::1", family: 6 }] : [{ address: "127.0.0.1", family: 4 }],
      })
      // A hosts-file alias serves only the ports this session opened for it.
      policy.grant("assets.dev.example", 3001)
      policy.grant("assets.dev.example", 24678)
      policy.grant("v6.dev.example", 3001)
      await expect(policy.resolveTarget({ host: "assets.dev.example", port: 3001 })).resolves.toEqual([
        { address: "127.0.0.1", family: 4 },
      ])
      await expect(policy.resolveTarget({ host: "assets.dev.example", port: 24678 })).resolves.toEqual([
        { address: "127.0.0.1", family: 4 },
      ])
      await expect(policy.resolveTarget({ host: "v6.dev.example", port: 3001 })).resolves.toEqual([
        { address: "::1", family: 6 },
      ])
      // Protected local ports remain blocked even for hosts-file aliases
      await expect(policy.resolveTarget({ host: "assets.dev.example", port: 22 })).rejects.toThrow(
        EgressPolicy.EgressDeniedError,
      )
      await expect(policy.resolveTarget({ host: "assets.dev.example", port: 4096 })).rejects.toThrow(
        EgressPolicy.EgressDeniedError,
      )
      // Conflicting hosts-file entry and DNS-only attacker alias are rejected
      await expect(policy.resolveTarget({ host: "conflicted.example", port: 3001 })).rejects.toThrow(
        EgressPolicy.EgressDeniedError,
      )
      await expect(policy.resolveTarget({ host: "127.0.0.1.evil.example", port: 3001 })).rejects.toThrow(
        EgressPolicy.EgressDeniedError,
      )
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  test("rejects mixed-class answers and sticky class changes including ungranted live hosts-file edits and granted hosts", async () => {
    const dir = mkdtempSync(path.join(tmpdir(), "opencode-hosts-rebind-"))
    const hostsPath = path.join(dir, "hosts")
    writeFileSync(hostsPath, "")
    const mixedHostsPath = path.join(dir, "mixed-hosts")
    writeFileSync(mixedHostsPath, "::1 preview.example\n")
    try {
      const mixed = EgressPolicy.makePolicy({
        hostsFilePath: mixedHostsPath,
        resolve: async () => [
          { address: "93.184.216.34", family: 4 },
          { address: "::1", family: 6 },
        ],
      })
      mixed.grant("preview.example", 5173)
      await expect(mixed.resolveTarget({ host: "preview.example", port: 5173 })).rejects.toThrow(
        /mixed address classes/i,
      )

      let phase: "public" | "loopback" | "private" = "public"
      const sharedStore = EgressPolicy.createPinStore()
      const policyA = EgressPolicy.makePolicy({
        pinStore: sharedStore,
        hostsFilePath: hostsPath,
        resolve: async () => {
          if (phase === "public") return [{ address: "93.184.216.34", family: 4 }]
          if (phase === "private") return [{ address: "192.168.1.50", family: 4 }]
          return [{ address: "127.0.0.1", family: 4 }]
        },
      })
      const policyB = EgressPolicy.makePolicy({
        pinStore: sharedStore,
        hostsFilePath: hostsPath,
        resolve: async () => [{ address: "127.0.0.1", family: 4 }],
      })

      // Ungranted host resolves public first, then hosts file is edited to add it as 127.0.0.1:
      // hosts file IS consulted, yet the prior public pin still blocks public -> loopback.
      policyA.grant("edited-live.example", 3001)
      policyB.grant("edited-live.example", 3001)
      await policyA.resolveTarget({ host: "edited-live.example", port: 3001 })
      writeFileSync(hostsPath, "127.0.0.1 edited-live.example local-first.example\n")
      phase = "loopback"
      const errLive = await policyA.resolveTarget({ host: "edited-live.example", port: 3001 }).catch((e) => e)
      expect(errLive).toBeInstanceOf(EgressPolicy.EgressDeniedError)
      expect(errLive.message).toContain("DNS address class changed")
      expect(errLive.message).not.toContain("127.0.0.1")
      expect(errLive.message).not.toContain("93.184.216.34")
      await expect(policyB.resolveTarget({ host: "edited-live.example", port: 3001 })).rejects.toThrow(
        /DNS address class changed/i,
      )

      // Granted host resolving public -> private or loopback is also blocked.
      phase = "public"
      policyA.grant("rebind.evil.example", 3001)
      await policyA.resolveTarget({ host: "rebind.evil.example", port: 3001 })
      phase = "private"
      await expect(policyA.resolveTarget({ host: "rebind.evil.example", port: 3001 })).rejects.toThrow(
        /DNS address class changed/i,
      )

      // Reverse direction: loopback -> public is also blocked.
      phase = "loopback"
      policyA.grant("local-first.example", 3001)
      await policyA.resolveTarget({ host: "local-first.example", port: 3001 })
      phase = "public"
      await expect(policyA.resolveTarget({ host: "local-first.example", port: 3001 })).rejects.toThrow(
        /DNS address class changed/i,
      )
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  test("preserves strict class continuity and local dev access at public pin capacity", async () => {
    const dir = mkdtempSync(path.join(tmpdir(), "opencode-hosts-cap-"))
    const hostsPath = path.join(dir, "hosts")
    writeFileSync(hostsPath, "127.0.0.1 app.dev.example assets.dev.example\n")
    try {
      let flipToPublic = false
      const pinStore = EgressPolicy.createPinStore({ maxPublicPins: 2, maxLocalPins: 4 })
      const policy = EgressPolicy.makePolicy({
        pinStore,
        hostsFilePath: hostsPath,
        resolve: async (host) => {
          if (host === "app.dev.example" || host === "assets.dev.example") {
            return flipToPublic ? [{ address: "93.184.216.34", family: 4 }] : [{ address: "127.0.0.1", family: 4 }]
          }
          return [{ address: "93.184.216.34", family: 4 }]
        },
      })
      // Fill public pin table to capacity (2/2).
      await policy.resolveTarget({ host: "a.example", port: 443 })
      await policy.resolveTarget({ host: "b.example", port: 443 })
      // New public host MUST fail closed (never admitted unpinned).
      await expect(policy.resolveTarget({ host: "c.example", port: 443 })).rejects.toThrow(/pin capacity exceeded/i)
      // Existing pinned public host still works.
      await expect(policy.resolveTarget({ host: "a.example", port: 443 })).resolves.toEqual([
        { address: "93.184.216.34", family: 4 },
      ])
      // Both granted primary app AND ungranted split-origin Vite asset work via localPins even with publicPins full!
      policy.grant("app.dev.example", 80)
      policy.grant("assets.dev.example", 3001)
      await expect(policy.resolveTarget({ host: "app.dev.example", port: 80 })).resolves.toEqual([
        { address: "127.0.0.1", family: 4 },
      ])
      await expect(policy.resolveTarget({ host: "assets.dev.example", port: 3001 })).resolves.toEqual([
        { address: "127.0.0.1", family: 4 },
      ])
      // And because both WERE pinned in localPins, flipping either to public is STILL blocked!
      flipToPublic = true
      await expect(policy.resolveTarget({ host: "app.dev.example", port: 80 })).rejects.toThrow(
        /DNS address class changed/i,
      )
      await expect(policy.resolveTarget({ host: "assets.dev.example", port: 3001 })).rejects.toThrow(
        /DNS address class changed/i,
      )
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  test("cancelled resolveTarget does not commit a pin", async () => {
    const abort = new AbortController()
    const pinStore = EgressPolicy.createPinStore()
    const policy = EgressPolicy.makePolicy({
      pinStore,
      resolve: async () => {
        abort.abort()
        return [{ address: "93.184.216.34", family: 4 }]
      },
    })
    await expect(policy.resolveTarget({ host: "aborted.example", port: 443 }, abort.signal)).rejects.toThrow(
      /cancelled/i,
    )
    expect(pinStore.publicPins.has("aborted.example")).toBe(false)
    expect(pinStore.localPins.has("aborted.example")).toBe(false)
  })
})

describe("EgressPolicy own interface addresses and special-purpose ranges", () => {
  test("own interface addresses count as loopback, read at every check, and are granted like loopback", () => {
    const own = { list: ["93.184.216.34", "192.168.1.50", "2001:4860:4860::8888"] }
    const policy = EgressPolicy.makePolicy({ allowPrivateLan: true, ownAddresses: () => own.list })
    const allowed = (host: string, ip: string) => policy.evaluateAddress(host, 443, ip).allowed
    expect(allowed("example.com", "93.184.216.34")).toBe(false)
    expect(allowed("example.com", "::ffff:93.184.216.34")).toBe(false)
    expect(allowed("example.com", "2001:4860:4860::8888")).toBe(false)
    expect(allowed("example.com", "192.168.1.50")).toBe(false)
    expect(allowed("example.com", "1.1.1.1")).toBe(true)
    expect(allowed("192.168.1.50", "192.168.1.50")).toBe(false)
    policy.grant("192.168.1.50", 443)
    expect(allowed("192.168.1.50", "192.168.1.50")).toBe(true)
    // A name that resolves to an own address is loopback too, and needs the OS hosts file as well as a grant.
    policy.grant("mine.example", 443)
    expect(policy.evaluateAddress("mine.example", 443, "192.168.1.50").allowed).toBe(false)
    own.list = []
    expect(allowed("example.com", "93.184.216.34")).toBe(true)
  })

  test("a name that answers with an own address is refused, and an address that becomes own before the dial is refused", async () => {
    const own = { list: [] as string[] }
    const policy = EgressPolicy.makePolicy({
      ownAddresses: () => own.list,
      resolve: async (host) =>
        host === "mixed.example"
          ? [
              { address: "93.184.216.34", family: 4 },
              { address: "1.1.1.1", family: 4 },
            ]
          : [{ address: "93.184.216.34", family: 4 }],
    })
    own.list = ["1.1.1.1"]
    await expect(policy.resolveTarget({ host: "mixed.example", port: 443 })).rejects.toThrow(
      /not authorized|mixed address classes/,
    )
    own.list = []
    const verified = await policy.resolveTarget({ host: "race.example", port: 443 })
    own.list = ["93.184.216.34"]
    await expect(policy.recheckBeforeConnect({ host: "race.example", port: 443 }, verified)).rejects.toThrow(
      /not authorized|reserved|loopback/,
    )
    own.list = []
    await policy.recheckBeforeConnect({ host: "race.example", port: 443 }, verified)
  })

  test("an interface list that cannot be read refuses the target", async () => {
    const policy = EgressPolicy.makePolicy({
      ownAddresses: () => {
        throw new Error("adapter table unavailable")
      },
      resolve: async () => [{ address: "93.184.216.34", family: 4 }],
    })
    await expect(policy.resolveTarget({ host: "example.com", port: 443 })).rejects.toThrow(/network addresses/)
  })

  test("IPv4-compatible, Teredo, IANA special-purpose and documentation addresses are refused", () => {
    const policy = EgressPolicy.makePolicy({ allowPrivateLan: false, ownAddresses: () => [] })
    const refused = [
      "::127.0.0.1",
      "::192.168.1.1",
      "::0.0.0.1",
      "2001:0:4136:e378:8000:63bf:80ff:fffe",
      "2001:0:4136:e378:8000:63bf:3f57:fefe",
      "192.0.0.1",
      "192.0.0.170",
      "192.0.2.1",
      "192.88.99.1",
      "198.18.0.1",
      "198.19.255.1",
      "198.51.100.1",
      "203.0.113.1",
      "2001:db8::1",
      "2001:10::1",
      "2001:2::1",
      "3fff::1",
      "5f00::1",
    ]
    for (const ip of refused) {
      expect(policy.evaluateAddress("example.test", 443, ip).allowed, ip).toBe(false)
    }
    for (const ip of ["192.0.1.1", "198.20.0.1", "203.0.114.1", "2001:0:4136:e378:8000:63bf:a247:27dd"]) {
      expect(policy.evaluateAddress("example.test", 443, ip).allowed, ip).toBe(true)
    }
  })
})
