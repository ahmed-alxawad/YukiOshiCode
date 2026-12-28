import { describe, expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { findProgram, pathFolders, programFile } from "./path-program.js"

const win = (PATH: string, extra: Record<string, string> = {}) => ({
  platform: "win32" as const,
  env: { PATH, ...extra },
})

// A fake disk: the checks record every file the resolver looks at.
function disk(files: string[]) {
  const checked: string[] = []
  const set = new Set(files)
  const isFile = (file: string) => {
    checked.push(file)
    return set.has(file)
  }
  return { checked, isFile }
}

describe("PATH folders", () => {
  test("empty and relative entries are dropped, quotes are removed", () => {
    expect(pathFolders(win(`;.;bin;C:tools;\\rooted;"C:\\Program Files\\Git\\cmd";;C:\\x`))).toEqual([
      "C:\\Program Files\\Git\\cmd",
      "C:\\x",
    ])
  })

  test("posix entries must start with a slash", () => {
    expect(pathFolders({ platform: "linux", env: { PATH: ":.:bin:/usr/bin:" } })).toEqual(["/usr/bin"])
  })

  test("the variable name is found in any case", () => {
    expect(pathFolders({ platform: "win32", env: { Path: "C:\\bin" } })).toEqual(["C:\\bin"])
  })
})

describe("findProgram", () => {
  test("never looks in a relative or empty PATH entry", () => {
    const fake = disk(["git.EXE", ".\\git.EXE", "bin\\git.EXE", "C:\\tools\\git.EXE"])
    const found = findProgram("git", { ...win(";.;bin;C:\\tools"), isFile: fake.isFile })
    expect(found).toBe("C:\\tools\\git.EXE")
    expect(fake.checked.every((file) => path.win32.isAbsolute(file) && !file.startsWith("."))).toBe(true)
    expect(fake.checked.some((file) => file.includes("bin\\"))).toBe(false)
  })

  test("PATHEXT decides the file names, in order", () => {
    const fake = disk(["C:\\n\\npx.CMD"])
    const found = findProgram("npx", { ...win("C:\\n", { PATHEXT: ".COM;.CMD" }), isFile: fake.isFile })
    expect(found).toBe("C:\\n\\npx.CMD")
    expect(fake.checked).toEqual(["C:\\n\\npx.COM", "C:\\n\\npx.CMD"])
  })

  test("a name that already has a PATHEXT extension is tried as it is", () => {
    const fake = disk(["C:\\bin\\build.bat"])
    expect(findProgram("build.bat", { ...win("C:\\bin"), isFile: fake.isFile })).toBe("C:\\bin\\build.bat")
    expect(fake.checked).toEqual(["C:\\bin\\build.bat"])
  })

  test("the first PATH folder wins", () => {
    const fake = disk(["C:\\a\\tool.EXE", "C:\\b\\tool.EXE"])
    expect(findProgram("tool", { ...win("C:\\b;C:\\a"), isFile: fake.isFile })).toBe("C:\\b\\tool.EXE")
  })

  test("a missing program is null, and a name with a folder is not a lookup", () => {
    const fake = disk(["C:\\bin\\rg.EXE"])
    expect(findProgram("gh", { ...win("C:\\bin"), isFile: fake.isFile })).toBeNull()
    expect(findProgram("C:\\bin\\rg", { ...win("C:\\bin"), isFile: fake.isFile })).toBeNull()
    expect(fake.checked).toEqual(["C:\\bin\\gh.COM", "C:\\bin\\gh.EXE", "C:\\bin\\gh.BAT", "C:\\bin\\gh.CMD"])
  })

  test("posix names are searched without extensions", () => {
    const fake = disk(["/usr/bin/git"])
    expect(findProgram("git", { platform: "linux", env: { PATH: "/usr/bin" }, isFile: fake.isFile })).toBe(
      "/usr/bin/git",
    )
  })
})

describe("programFile", () => {
  test("off Windows the name is unchanged, even for a shell line", () => {
    expect(programFile("git", { platform: "linux", env: { PATH: "/usr/bin" } })).toBe("git")
  })

  test("on Windows a PATH match is passed as a full path", () => {
    const fake = disk(["C:\\git\\cmd\\git.EXE"])
    expect(programFile("git", { ...win("C:\\git\\cmd"), isFile: fake.isFile })).toBe("C:\\git\\cmd\\git.EXE")
  })

  test("on Windows a name that PATH does not hold becomes an absolute path that does not search the folder", () => {
    const fake = disk(["git.EXE"])
    const file = programFile("git", { ...win(".;bin"), isFile: fake.isFile, directory: "C:\\Windows" })
    expect(file).toBe("C:\\Windows\\git")
    expect(path.win32.isAbsolute(file)).toBe(true)
  })
})

test.skipIf(process.platform === "win32")("a broken link on PATH is not a program", () => {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "yukioshi-path-program-"))
  try {
    fs.symlinkSync(path.join(folder, "missing"), path.join(folder, "tool"))
    expect(findProgram("tool", { env: { PATH: folder } })).toBeNull()
  } finally {
    fs.rmSync(folder, { recursive: true, force: true })
  }
})

test.skipIf(process.platform === "win32")("an environment without PATH uses this process's PATH", () => {
  expect(findProgram("sh", { env: {} })).toBe(findProgram("sh"))
  expect(findProgram("sh")).not.toBeNull()
})
