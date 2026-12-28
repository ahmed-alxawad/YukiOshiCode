import { afterAll, describe, expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { shellProfile } from "../src/policy"

// Tool caches for sandboxed commands live in YukiOshi's own cache folder, so no shared folder of the user
// becomes writable. A variable the user has set keeps its value.
describe("sandbox tool caches", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "policy-test-"))
  const home = path.join(root, "home")
  const project = path.join(root, "project")
  const cache = path.join(root, "yukioshi-cache")
  const base = { project: [project], writable: [], protected: [], temporary: path.join(root, "tmp"), home, network: "allow" as const, platform: "linux" as const }

  test("point the tools at folders under the cache folder", () => {
    const profile = shellProfile({ ...base, cache, env: {} })
    expect(profile.environment.set.UV_CACHE_DIR).toBe(path.join(cache, "sandbox", "uv"))
    expect(profile.environment.set.CCACHE_DIR).toBe(path.join(cache, "sandbox", "ccache"))
    expect(profile.environment.set.npm_config_devdir).toBe(path.join(cache, "sandbox", "node-gyp"))
    expect(profile.environment.set.GRADLE_USER_HOME).toBe(path.join(cache, "sandbox", "gradle"))
  })

  test("keep a variable the user has set", () => {
    const profile = shellProfile({ ...base, cache, env: { UV_CACHE_DIR: "/mine", CCACHE_DIR: undefined } })
    expect(profile.environment.set.UV_CACHE_DIR).toBeUndefined()
    expect(profile.environment.set.CCACHE_DIR).toBe(path.join(cache, "sandbox", "ccache"))
  })

  test("sets no tool variables without a cache folder", () => {
    const profile = shellProfile({ ...base, env: {} })
    expect(profile.environment.set.UV_CACHE_DIR).toBeUndefined()
    expect(profile.environment.set.TMPDIR).toBe(base.temporary)
  })

  test("the cache folder itself stays writable, so the tools can use it", () => {
    const profile = shellProfile({ ...base, cache, env: {} })
    expect(profile.filesystem.allowWrite.map((rule) => rule.path)).toContain(path.join(cache, "sandbox"))
  })

  afterAll(() => rmSync(root, { recursive: true, force: true }))
})
