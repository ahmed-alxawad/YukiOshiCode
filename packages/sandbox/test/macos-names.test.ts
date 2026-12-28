import { describe, expect, test } from "bun:test"
import { caselessName } from "../src/seatbelt"
import { assertNotInside } from "../src/hidden"

// These run on every platform: the macOS rules are checked with the platform given, not the host.
describe("names on case-insensitive volumes", () => {
  const pattern = (name: string) => new RegExp(`(^|/)${caselessName(name)}(/|$)`)

  test("a protected name matches in any letter case", () => {
    expect(pattern(".git").test("/work/proj/.GIT/hooks/pre-commit")).toBe(true)
    expect(pattern(".env").test("/work/proj/.Env")).toBe(true)
    expect(pattern(".git").test("/work/proj/.github/x")).toBe(false)
    expect(pattern(".git").test("/work/proj/mygit/x")).toBe(false)
  })

  test("names with dots keep their dot", () => {
    expect(pattern(".git").test("/work/proj/Xgit/x")).toBe(false)
  })

  test("a writable folder inside a hidden one is refused whatever the case on macOS", () => {
    const rules = [{ path: "/Users/a/Proj/.GIT/objects", kind: "subtree" as const }]
    expect(() => assertNotInside(rules, ["/Users/a/Proj/.git"], "darwin")).toThrow("inside")
    // The path functions of a Windows host ignore letter case whatever platform is named.
    if (process.platform !== "win32")
      expect(() => assertNotInside(rules, ["/Users/a/Proj/.git"], "linux")).not.toThrow()
  })
})
