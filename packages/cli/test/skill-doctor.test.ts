import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { formatSkillCosts, frontmatterField, scanSkills } from "../src/skill/doctor"

describe("yukioshi skill doctor", () => {
  test("reads name and description from frontmatter, including folded blocks", () => {
    expect(frontmatterField('---\nname: "alpha"\ndescription: Does things\n---\nbody', "description")).toBe("Does things")
    expect(frontmatterField("---\nname: beta\ndescription: >\n  Line one\n  line two\nmodel: x\n---\n", "description")).toBe(
      "Line one line two",
    )
    expect(frontmatterField("no frontmatter", "name")).toBeUndefined()
  })

  test("estimates each skill's cost, sorted largest first, and warns about a missing description", async () => {
    const base = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "skill-doctor-")))
    try {
      await fs.mkdir(path.join(base, "small"), { recursive: true })
      await fs.writeFile(path.join(base, "small", "SKILL.md"), "---\nname: small\ndescription: hi\n---\n")
      await fs.mkdir(path.join(base, "nested", "big"), { recursive: true })
      await fs.writeFile(path.join(base, "nested", "big", "SKILL.md"), `---\nname: big\ndescription: ${"x".repeat(396)}\n---\n`)
      await fs.mkdir(path.join(base, "bare"), { recursive: true })
      await fs.writeFile(path.join(base, "bare", "SKILL.md"), "just a body\n")
      const costs = await scanSkills([base, path.join(base, "not-there")])
      expect(costs.map((item) => item.name)).toEqual(["big", "small", "bare"])
      expect(costs[0]!.tokens).toBe(Math.ceil((3 + 396) / 4))
      expect(costs[2]!.warnings).toHaveLength(1)
      const lines = formatSkillCosts(costs)
      expect(lines.at(-1)).toContain("3 skill(s)")
      expect(lines.some((line) => line.startsWith("warning: bare"))).toBe(true)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  test("says so when there are no skills", () => {
    expect(formatSkillCosts([])).toEqual(["No skills found in the skill folders."])
  })
})
