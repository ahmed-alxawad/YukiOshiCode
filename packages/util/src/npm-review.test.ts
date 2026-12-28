import { describe, expect, test } from "bun:test"
import { mkdtemp, mkdir, readdir, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { extractForReview } from "./npm.js"

/** Packs `files` (relative path to contents) as a registry-style tarball whose entries sit under `package/`. */
async function tarball(files: Record<string, string>) {
  const root = await mkdtemp(path.join(tmpdir(), "npm-review-src-"))
  await mkdir(path.join(root, "package"))
  for (const [name, body] of Object.entries(files)) await writeFile(path.join(root, "package", name), body)
  const archive = path.join(root, "plugin.tgz")
  const proc = Bun.spawn(["tar", "-czf", archive, "-C", root, "package"], { stdout: "ignore", stderr: "pipe" })
  if ((await proc.exited) !== 0) throw new Error("tar failed")
  return { root, archive }
}

describe("extractForReview", () => {
  test("reads the manifest of a package without running its lifecycle scripts", async () => {
    const staging = await mkdtemp(path.join(tmpdir(), "npm-review-out-"))
    const marker = path.join(staging, "ran.txt")
    const { root, archive } = await tarball({
      "package.json": JSON.stringify({
        name: "fake-plugin",
        version: "2.0.0",
        main: "index.js",
        scripts: {
          preinstall: `node -e "require('fs').writeFileSync('${marker}', 'x')"`,
          postinstall: "exit 1",
        },
      }),
      "index.js": "module.exports = {}\n",
    })
    try {
      const manifest = await extractForReview(`file:${archive}`, path.join(staging, "pkg"))
      expect(manifest.version).toBe("2.0.0")
      expect(manifest.main).toBe("index.js")
      expect(manifest.scripts).toEqual({
        preinstall: `node -e "require('fs').writeFileSync('${marker}', 'x')"`,
        postinstall: "exit 1",
      })
      expect(await readdir(staging)).not.toContain("ran.txt")
    } finally {
      await rm(root, { recursive: true, force: true })
      await rm(staging, { recursive: true, force: true })
    }
  })

  test("fails when the package has no package.json", async () => {
    const staging = await mkdtemp(path.join(tmpdir(), "npm-review-out-"))
    const { root, archive } = await tarball({ "index.js": "" })
    try {
      await rm(path.join(root, "package", "index.js"))
      await expect(extractForReview(`file:${archive}`, path.join(staging, "pkg"))).rejects.toThrow()
    } finally {
      await rm(root, { recursive: true, force: true })
      await rm(staging, { recursive: true, force: true })
    }
  })
})
