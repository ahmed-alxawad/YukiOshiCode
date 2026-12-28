import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import type { Npm } from "@yukioshi/util/npm"
import { downloadDisabled, downloadable, install } from "../../src/lsp/install.js"
import { Clangd, Lua, Pyright, RustAnalyzer, Ty, TypeScript } from "../../src/lsp/server.js"

function fakeNpm(calls: string[][]) {
  return {
    which: (pkg: string, bin?: string) => {
      calls.push([pkg, bin ?? ""])
      return Effect.succeed(`/cache/${pkg}/${bin ?? "default"}`)
    },
  } as unknown as Npm.Interface
}

const exe = process.platform === "win32" ? ".exe" : ""

describe("language server download", () => {
  test("YUKIOSHI_DISABLE_LSP_DOWNLOAD turns downloads off only for 1 or true", () => {
    expect(downloadDisabled({ YUKIOSHI_DISABLE_LSP_DOWNLOAD: "1" })).toBe(true)
    expect(downloadDisabled({ YUKIOSHI_DISABLE_LSP_DOWNLOAD: "TRUE" })).toBe(true)
    expect(downloadDisabled({ YUKIOSHI_DISABLE_LSP_DOWNLOAD: "0" })).toBe(false)
    expect(downloadDisabled({})).toBe(false)
  })

  test("only servers with a download source may be downloaded", () => {
    expect(downloadable(TypeScript)).toBe(true)
    expect(downloadable(Pyright)).toBe(true)
    expect(downloadable(RustAnalyzer)).toBe(false)
    expect(downloadable(Ty)).toBe(false)
    expect(downloadable(Clangd)).toBe(true)
    expect(downloadable(Lua)).toBe(true)
  })

  test("npm servers are installed from their package, with the program the server runs", async () => {
    const calls: string[][] = []
    const npm = fakeNpm(calls)
    expect(await install(Pyright, { npm, bin: "/bin" })).toBe("/cache/pyright/pyright-langserver")
    expect(await install(TypeScript, { npm, bin: "/bin" })).toBe("/cache/typescript-language-server/default")
    expect(calls).toEqual([
      ["pyright", "pyright-langserver"],
      ["typescript-language-server", ""],
    ])
  })

  test("a server without a download source is never installed", async () => {
    const calls: string[][] = []
    expect(await install(RustAnalyzer, { npm: fakeNpm(calls), bin: "/bin" })).toBeUndefined()
    expect(calls).toEqual([])
  })

  test("an earlier clangd download is used without any request", async () => {
    const bin = await mkdtemp(path.join(os.tmpdir(), "yuki-lsp-bin-"))
    try {
      const program = path.join(bin, "clangd_17.0.3", "bin", "clangd" + exe)
      await mkdir(path.dirname(program), { recursive: true })
      await writeFile(program, "")
      const requests: string[] = []
      const fetchImpl = (async (url: string) => {
        requests.push(String(url))
        throw new Error("no network in tests")
      }) as unknown as typeof fetch
      expect(await install(Clangd, { npm: fakeNpm([]), bin, fetch: fetchImpl })).toBe(program)
      expect(requests).toEqual([])
    } finally {
      await rm(bin, { recursive: true, force: true })
    }
  })

  test("an earlier lua-language-server install is used without any request", async () => {
    const bin = await mkdtemp(path.join(os.tmpdir(), "yuki-lsp-bin-"))
    try {
      const program = path.join(bin, `lua-language-server-${process.arch}-${process.platform}`, "bin", "lua-language-server" + exe)
      await mkdir(path.dirname(program), { recursive: true })
      await writeFile(program, "")
      const fetchImpl = (async () => {
        throw new Error("no network in tests")
      }) as unknown as typeof fetch
      expect(await install(Lua, { npm: fakeNpm([]), bin, fetch: fetchImpl })).toBe(program)
    } finally {
      await rm(bin, { recursive: true, force: true })
    }
  })

  test("a release without an asset for this host downloads nothing", async () => {
    const bin = await mkdtemp(path.join(os.tmpdir(), "yuki-lsp-bin-"))
    try {
      const requests: string[] = []
      const fetchImpl = (async (url: string) => {
        requests.push(String(url))
        return new Response(JSON.stringify({ tag_name: "v1", assets: [{ name: "clangd-plan9-v1.zip", browser_download_url: "https://example.invalid/x.zip" }] }), { status: 200 })
      }) as unknown as typeof fetch
      expect(await install(Clangd, { npm: fakeNpm([]), bin, fetch: fetchImpl })).toBeUndefined()
      expect(requests).toEqual(["https://api.github.com/repos/clangd/clangd/releases/latest"])
    } finally {
      await rm(bin, { recursive: true, force: true })
    }
  })

  test("a failed release request is not an installed server; a network error reaches the caller", async () => {
    const bin = await mkdtemp(path.join(os.tmpdir(), "yuki-lsp-bin-"))
    try {
      const refused = (async () => new Response("", { status: 403 })) as unknown as typeof fetch
      expect(await install(Clangd, { npm: fakeNpm([]), bin, fetch: refused })).toBeUndefined()
      const offline = (async () => {
        throw new Error("offline")
      }) as unknown as typeof fetch
      await expect(install(Lua, { npm: fakeNpm([]), bin, fetch: offline })).rejects.toThrow("offline")
    } finally {
      await rm(bin, { recursive: true, force: true })
    }
  })
})
