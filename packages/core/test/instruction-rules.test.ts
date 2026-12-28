import { describe, expect, test } from "bun:test"
import { InstructionRules } from "@yukioshi/core/instruction-rules"

const rule = (paths: string) => InstructionRules.parse(`---\npaths: ${paths}\n---\nUse strict types.\n`)!

describe("InstructionRules.compile", () => {
  test("a double star crosses folders, and also matches no folder at all", () => {
    const pattern = InstructionRules.compile("src/**/*.ts")
    expect(pattern.test("src/a.ts")).toBe(true)
    expect(pattern.test("src/deep/er/a.ts")).toBe(true)
    expect(pattern.test("lib/a.ts")).toBe(false)
    expect(pattern.test("src/a.tsx")).toBe(false)
  })

  test("a single star and a question mark stay within one folder", () => {
    expect(InstructionRules.compile("src/*.ts").test("src/a/b.ts")).toBe(false)
    expect(InstructionRules.compile("src/?.ts").test("src/ab.ts")).toBe(false)
    expect(InstructionRules.compile("src/?.ts").test("src/a.ts")).toBe(true)
  })

  test("regex characters in a pattern are literal", () => {
    expect(InstructionRules.compile("a+(b).md").test("a+(b).md")).toBe(true)
    expect(InstructionRules.compile("a+(b).md").test("aab.md")).toBe(false)
  })
})

describe("InstructionRules.compile matching", () => {
  // A rule file comes from the repository: nested wildcards must not make matching take exponential time.
  test("many nested double stars answer at once on a long path", () => {
    const pattern = InstructionRules.compile(`${"**/".repeat(40)}x.ts`)
    const file = `${Array(60).fill("ab").join("/")}/y.ts`
    const started = performance.now()
    expect(pattern.test(file)).toBe(false)
    expect(performance.now() - started).toBeLessThan(1000)
  })

  test("a name with a character outside the basic plane matches its own pattern", () => {
    expect(InstructionRules.compile("notes/📝*.md").test("notes/📝 todo.md")).toBe(true)
    expect(InstructionRules.compile("notes/📝?.md").test("notes/📝x.md")).toBe(true)
  })

  test("a double star in the middle matches folders, and never a partial name", () => {
    const pattern = InstructionRules.compile("a/**/b")
    expect(pattern.test("a/b")).toBe(true)
    expect(pattern.test("a/x/y/b")).toBe(true)
    expect(pattern.test("a/xb")).toBe(false)
    expect(pattern.test("a/b/c")).toBe(false)
  })
})

describe("InstructionRules.parse", () => {
  test("reads the body after the front matter and the list of paths", () => {
    const parsed = rule(`["src/**/*.ts"]`)
    expect(parsed.body).toBe("Use strict types.")
    expect(InstructionRules.matches(parsed, "src/x/y.ts")).toBe(true)
    expect(InstructionRules.matches(parsed, "docs/y.md")).toBe(false)
  })

  test("accepts one glob given as a string", () => {
    expect(InstructionRules.matches(rule(`"*.md"`), "readme.md")).toBe(true)
  })

  test("a file with no usable paths is not a rule", () => {
    expect(InstructionRules.parse("just notes\n")).toBeUndefined()
    expect(InstructionRules.parse("---\nname: x\n---\nbody\n")).toBeUndefined()
    expect(InstructionRules.parse("---\npaths: []\n---\nbody\n")).toBeUndefined()
  })

  test("a pattern that leaves the project is dropped, the others stay", () => {
    const parsed = rule(`["/etc/**", "../**", "~/secret/*", "src/*.ts"]`)
    expect(parsed.patterns).toHaveLength(1)
    expect(InstructionRules.matches(parsed, "src/a.ts")).toBe(true)
    expect(InstructionRules.parse(`---\npaths: ["/etc/**"]\n---\nbody\n`)).toBeUndefined()
  })
})
