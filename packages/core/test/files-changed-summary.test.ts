import { describe, expect, test } from "bun:test"
import { combineFileChanges, formatFileChanges, summarizeFileChanges } from "@yukioshi/core/files-changed-summary"

describe("combineFileChanges", () => {
  test("combines turns per file, summing counts and keeping the latest status", () => {
    const combined = combineFileChanges(
      [
        { file: "a.ts", additions: 10, deletions: 0, status: "added" },
        { file: "b.ts", additions: 5, deletions: 1, status: "modified" },
      ],
      [
        { file: "a.ts", additions: 4, deletions: 2, status: "modified" },
        { file: "c.ts", additions: 8, deletions: 0, status: "added" },
      ],
    )
    expect(combined).toEqual([
      { file: "a.ts", additions: 14, deletions: 2, status: "modified" },
      { file: "b.ts", additions: 5, deletions: 1, status: "modified" },
      { file: "c.ts", additions: 8, deletions: 0, status: "added" },
    ])
  })

  test("handles undefined and empty change sets", () => {
    const changes = [{ file: "x.ts", additions: 1, deletions: 0, status: "added" as const }]
    expect(combineFileChanges(undefined, changes, [], undefined)).toEqual(changes)
    expect(combineFileChanges([], [])).toEqual([])
  })
})

describe("summarizeFileChanges", () => {
  test("sorts entries, totals counts, and trims absolute paths to the root", () => {
    const summary = summarizeFileChanges(
      [
        { file: "/repo/src/z.ts", additions: 0, deletions: 4, status: "deleted" },
        { file: "/repo/src/a.ts", additions: 10, deletions: 2, status: "modified" },
      ],
      "/repo",
    )
    expect(summary).toEqual({
      files: 2,
      additions: 10,
      deletions: 6,
      entries: [
        { path: "src/a.ts", additions: 10, deletions: 2, status: "modified" },
        { path: "src/z.ts", additions: 0, deletions: 4, status: "deleted" },
      ],
      remaining: 0,
    })
  })

  test("omits entries without a file path", () => {
    expect(summarizeFileChanges([{ additions: 2, deletions: 1 }])).toEqual({
      files: 0,
      additions: 0,
      deletions: 0,
      entries: [],
      remaining: 0,
    })
  })
})

describe("formatFileChanges", () => {
  test("labels added and deleted files with signed counts", () => {
    expect(
      formatFileChanges([
        { file: "old.ts", additions: 0, deletions: 5, status: "deleted" },
        { file: "src/b.ts", additions: 12, deletions: 0, status: "added" },
        { file: "src/a.ts", additions: 30, deletions: 2, status: "modified" },
      ]),
    ).toBe(
      ["Changed 3 files  +42 −7", "  old.ts (deleted)  −5", "  src/a.ts  +30 −2", "  src/b.ts (new)  +12"].join("\n"),
    )
  })

  test("truncates after eight entries and omits empty summaries", () => {
    const changes = Array.from({ length: 9 }, (_, index) => ({
      file: `file-${index}.ts`,
      additions: 1,
      deletions: 0,
    }))
    expect(formatFileChanges(changes).split("\n")).toHaveLength(10)
    expect(formatFileChanges(changes)).toContain("  … and 1 more")
    expect(formatFileChanges([])).toBe("")
  })
})
