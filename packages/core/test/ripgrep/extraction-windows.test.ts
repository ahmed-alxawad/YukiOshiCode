import { expect, it } from "bun:test"
import { extraction } from "../../src/ripgrep/release"

// A bare "tar" on Windows is looked up in the current folder first, so the System32 copy is named by path.
it("unpacks on Windows with the System32 tar, not a bare name", () => {
  const tool = extraction("C:\\dl\\a.tar.gz", "C:\\dl", "tar.gz", { platform: "win32", windowsDirectory: "C:\\Windows" })
  expect(tool.command).toBe("C:\\Windows\\System32\\tar.exe")
})

it("off Windows the tar on PATH is used", () => {
  const tool = extraction("/dl/a.tar.gz", "/dl", "tar.gz", { platform: "linux" })
  expect(tool.command).toBe("tar")
})
