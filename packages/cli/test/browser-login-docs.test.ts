import { expect, test } from "bun:test"
import path from "node:path"
import { SIGN_IN_ENABLED } from "@yukioshi/core/browser-control/sign-in"

const root = path.join(import.meta.dir, "../../..")

// While the sign-in commands are switched off, no page or help text may promise that they save one.
test("docs and help say that website sign-ins are switched off", async () => {
  if (SIGN_IN_ENABLED) return
  for (const [file, mention] of [
    ["docs/commands.md", "yukioshi browser login add"],
    ["docs/features.md", "- Sign-ins:"],
    ["packages/cli/src/commands/commands.ts", "Sign-ins per website"],
  ]) {
    const lines = (await Bun.file(path.join(root, file)).text()).split("\n").filter((line) => line.includes(mention))
    expect(lines.length, file).toBeGreaterThan(0)
    for (const line of lines) expect(line, file).toContain("switched off in this version")
  }
})
