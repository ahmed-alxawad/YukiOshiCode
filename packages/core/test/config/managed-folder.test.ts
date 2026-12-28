import { expect, test } from "bun:test"
import { ConfigDiscovery } from "@yukioshi/core/config/discovery"

test("managed settings have a fixed system folder on Linux, macOS and Windows", () => {
  expect(String(ConfigDiscovery.systemDirectory("linux"))).toBe("/etc/yukioshi")
  expect(String(ConfigDiscovery.systemDirectory("darwin"))).toBe("/Library/Application Support/yukioshi")
  // ProgramData on Windows' own drive, whatever %ProgramData% says.
  expect(String(ConfigDiscovery.systemDirectory("win32", () => "D:\\Windows"))).toBe("D:\\ProgramData\\yukioshi")
})

test("a user name cannot point the macOS preferences outside Managed Preferences", () => {
  const machine = (domain: string) => `/Library/Managed Preferences/${domain}.plist`
  const personal = (domain: string) => `/Library/Managed Preferences/sam/${domain}.plist`
  const domains = ["com.yukioshi.managed", "ai.opencode.managed"]
  expect(ConfigDiscovery.preferencePaths("../x").map(String)).toEqual(domains.map(machine))
  expect(ConfigDiscovery.preferencePaths("sam").map(String)).toEqual(
    domains.flatMap((domain) => [personal(domain), machine(domain)]),
  )
})
