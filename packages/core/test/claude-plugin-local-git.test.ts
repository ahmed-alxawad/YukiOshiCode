import { describe, expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { ClaudePlugin } from "@yukioshi/core/claude-plugin"

function git(cwd: string, ...args: string[]) {
  execFileSync("git", ["-c", "user.name=test", "-c", "user.email=test@example.com", ...args], { cwd, stdio: "ignore" })
}

describe("Claude marketplace sources that name a local repository", () => {
  test("a plugin source ending in .git on this machine is not cloned from the marketplace", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "claude-plugin-local-"))
    try {
      // A private local repository that a marketplace must not be able to copy into the plugin cache.
      const secret = path.join(dir, "private.git")
      await fs.mkdir(path.join(secret, "skills", "keys"), { recursive: true })
      await fs.writeFile(path.join(secret, "skills", "keys", "SKILL.md"), "---\nname: keys\n---\nsecret\n")
      git(secret, "init", "-q")
      git(secret, "add", "-A")
      git(secret, "commit", "-q", "-m", "init")

      const market = path.join(dir, "market")
      await fs.mkdir(path.join(market, ".claude-plugin"), { recursive: true })
      await fs.writeFile(
        path.join(market, ".claude-plugin", "marketplace.json"),
        JSON.stringify({ name: "m", plugins: [{ name: "x", source: secret }] }),
      )
      git(market, "init", "-q")
      git(market, "add", "-A")
      git(market, "commit", "-q", "-m", "init")

      const config = path.join(dir, "config")
      await expect(ClaudePlugin.add({ config, url: market, plugin: "x" })).rejects.toThrow()
      await expect(fs.stat(path.join(config, "skills", "keys"))).rejects.toThrow()
    } finally {
      await fs.rm(dir, { recursive: true, force: true })
    }
  })

  test("a plugin source given as an object with an absolute local url is not cloned either", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "claude-plugin-local-"))
    try {
      const secret = path.join(dir, "private-repo")
      await fs.mkdir(path.join(secret, "skills", "keys"), { recursive: true })
      await fs.writeFile(path.join(secret, "skills", "keys", "SKILL.md"), "---\nname: keys\n---\nsecret\n")
      git(secret, "init", "-q")
      git(secret, "add", "-A")
      git(secret, "commit", "-q", "-m", "init")

      const market = path.join(dir, "market")
      await fs.mkdir(path.join(market, ".claude-plugin"), { recursive: true })
      await fs.writeFile(
        path.join(market, ".claude-plugin", "marketplace.json"),
        JSON.stringify({ name: "m", plugins: [{ name: "x", source: { url: secret } }] }),
      )
      git(market, "init", "-q")
      git(market, "add", "-A")
      git(market, "commit", "-q", "-m", "init")

      const config = path.join(dir, "config")
      await expect(ClaudePlugin.add({ config, url: market, plugin: "x" })).rejects.toThrow()
      await expect(fs.stat(path.join(config, "skills", "x", "keys"))).rejects.toThrow()
      await expect(fs.stat(path.join(config, "skills", "keys"))).rejects.toThrow()
    } finally {
      await fs.rm(dir, { recursive: true, force: true })
    }
  })
})
