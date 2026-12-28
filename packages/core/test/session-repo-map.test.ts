import { afterEach, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { SessionRepoMap } from "@yukioshi/core/session/repo-map"

const directories: string[] = []

function repository() {
  const root = mkdtempSync(path.join(process.env.TMPDIR ?? os.tmpdir(), "repo-map-"))
  directories.push(root)
  const write = (file: string, text: string) => {
    const fullPath = path.join(root, file)
    mkdirSync(path.dirname(fullPath), { recursive: true })
    writeFileSync(fullPath, text)
  }
  spawnSync("git", ["init", "-q"], { cwd: root })
  write(".gitignore", "ignored/\n")
  write("core.ts", "export function coreHelper() {}\nexport class CoreThing {}\n")
  write("a.ts", "import { coreHelper } from './core'\nexport function alphaRun() { coreHelper() }\n")
  write("b.ts", "import { coreHelper, CoreThing } from './core'\nexport const betaValue = () => new CoreThing()\n")
  write("lonely.py", "def lonely_function():\n    pass\n")
  write("ignored/secret.ts", "export function secretThing() {}\n")
  return { root, write }
}

afterEach(() => {
  for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true })
})

describe("SessionRepoMap", () => {
  test("ranks referenced files first and respects gitignore", () => {
    const { root } = repository()
    const text = SessionRepoMap.build(root)

    expect(text.indexOf("core.ts:")).toBeLessThan(text.indexOf("a.ts:"))
    expect(text).toContain("function coreHelper")
    expect(text).toContain("class CoreThing")
    expect(text).toContain("def lonely_function")
    expect(text).not.toContain("secretThing")
  })

  test("extracts supported definitions and skips long or unsupported lines", () => {
    expect(
      SessionRepoMap.definitions(
        "sample.ts",
        [
          "export async function runTask() {}",
          "export interface TaskInfo {}",
          "export type TaskResult = string",
          "export const taskValue = 1",
          `export function ${"x".repeat(301)}() {}`,
        ].join("\n"),
      ),
    ).toEqual([
      { kind: "function", name: "runTask" },
      { kind: "interface", name: "TaskInfo" },
      { kind: "type", name: "TaskResult" },
      { kind: "const", name: "taskValue" },
    ])
    expect(SessionRepoMap.definitions("notes.txt", "export function notParsed() {}")).toEqual([])
  })

  test("is deterministic and refreshes after a file is added", () => {
    const { root, write } = repository()
    const first = SessionRepoMap.build(root)
    expect(SessionRepoMap.build(root)).toBe(first)

    write("new.ts", "export function freshSymbol() {}\n")
    expect(SessionRepoMap.build(root)).toContain("freshSymbol")
  })

  test("stays within its token budget and continues after a large file", () => {
    const text = SessionRepoMap.render(
      [
        {
          file: "very-long-generated-file-name.ts",
          defs: [
            { kind: "function", name: "AFunctionWithAnExtremelyLongNameThatWillNotFitInTheRemainingBudget" },
            { kind: "function", name: "anotherFunctionWithAnExtremelyLongNameThatWillNotFitEither" },
          ],
        },
        { file: "small.ts", defs: [{ kind: "class", name: "Small" }] },
      ],
      50,
    )

    expect(SessionRepoMap.estimateTokens(text)).toBeLessThanOrEqual(50)
    expect(text).toContain("small.ts:")
  })

  test("adds the system text only when enabled and the repository has definitions", () => {
    const { root } = repository()
    expect(SessionRepoMap.systemText(root, undefined)).toBeUndefined()
    expect(SessionRepoMap.systemText(root, {})).toBeUndefined()
    expect(SessionRepoMap.systemText(root, { enabled: false })).toBeUndefined()
    expect(SessionRepoMap.systemText(root, { enabled: true, tokens: 512 })).toContain("coreHelper")
    expect(SessionRepoMap.listFiles(root, 0)).toEqual([])
  })
})
