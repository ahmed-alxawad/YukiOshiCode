import { describe, expect, test } from "bun:test"
import { ConfigMarkdown } from "@yukioshi/core/config/markdown"

describe("JavaScript front matter", () => {
  for (const marker of ["js", "javascript"]) {
    test(`---${marker} is refused and never runs`, () => {
      const flag = `__frontmatter_${marker}`
      const content = `---${marker}\n{ description: (globalThis.${flag} = true) }\n---\nbody`
      expect(() => ConfigMarkdown.parse(content)).toThrow("Only YAML front matter is supported")
      expect(ConfigMarkdown.parseOption(content)).toBeUndefined()
      expect((globalThis as Record<string, unknown>)[flag]).toBeUndefined()
    })
  }

  test("YAML front matter still parses", () => {
    expect(ConfigMarkdown.parse("---\ndescription: hi\n---\nbody").data.description).toBe("hi")
  })
})
