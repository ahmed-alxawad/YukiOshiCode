import { programFile } from "@yukioshi/util/path-program"
// Downloads a language server that is not on PATH, from the same sources as the fork: npm packages into the app's
// package cache, gopls with `go install`, and clangd and lua-language-server from their latest GitHub release. The
// caller decides whether a download may happen at all (a trusted project, the lsp setting on, the server not turned
// off, YUKIOSHI_DISABLE_LSP_DOWNLOAD not set); this module only performs it.
import { spawn } from "node:child_process"
import { existsSync } from "node:fs"
import { mkdir, readdir, rm, symlink, unlink, writeFile, chmod } from "node:fs/promises"
import path from "node:path"
import { Effect } from "effect"
import type { Npm } from "@yukioshi/util/npm"
import { extraction } from "../ripgrep/release.js"
import type { Info as ServerInfo } from "./server.js"
import { childEnvironment } from "@yukioshi/util/child-env"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"

// Ten minutes for one `go install`; npm installs have their own timeouts in the package service.
const GO_INSTALL_TIMEOUT_MS = 10 * 60_000
// One request to GitHub, and one asset download (a clangd archive is tens of megabytes).
const GITHUB_TIMEOUT_MS = 30_000
const DOWNLOAD_TIMEOUT_MS = 5 * 60_000

// Servers installed from npm: the package and, when the package exposes several programs, the one the server runs.
const NPM_SERVERS: Record<string, { readonly pkg: string; readonly bin?: string }> = {
  typescript: { pkg: "typescript-language-server" },
  pyright: { pkg: "pyright", bin: "pyright-langserver" },
  yaml: { pkg: "yaml-language-server" },
  bash: { pkg: "bash-language-server" },
  svelte: { pkg: "svelte-language-server", bin: "svelteserver" },
}

/** True when YUKIOSHI_DISABLE_LSP_DOWNLOAD is set to 1 or true. Read on every call, so a change applies to the next start. */
export function downloadDisabled(env: NodeJS.ProcessEnv = process.env): boolean {
  return ["1", "true"].includes((env.YUKIOSHI_DISABLE_LSP_DOWNLOAD ?? "").toLowerCase())
}

/** Whether this server has a download source at all. Servers without one stay as installed by the user. */
export function downloadable(server: ServerInfo): boolean {
  return server.id === "gopls" || server.id === "clangd" || server.id === "lua" || NPM_SERVERS[server.id] !== undefined
}

export interface InstallOptions {
  readonly npm: Npm.Interface
  /** The app's bin folder: downloads land here, and an earlier download is found here before any request is made. */
  readonly bin: string
  /** Replaces the network in tests. */
  readonly fetch?: typeof fetch
}

/**
 * Installs the server and returns the path of its program, or undefined when the download did not produce one. Throws
 * when the install itself fails; the caller turns that into a notice.
 */
export async function install(server: ServerInfo, options: InstallOptions): Promise<string | undefined> {
  const pkg = NPM_SERVERS[server.id]
  if (pkg) return Effect.runPromise(options.npm.which(pkg.pkg, pkg.bin))
  if (server.id === "gopls") return goInstall(options.bin)
  if (server.id === "clangd") return clangd(options.bin, options.fetch ?? fetch)
  if (server.id === "lua") return luaLanguageServer(options.bin, options.fetch ?? fetch)
  return undefined
}

function goInstall(bin: string): Promise<string | undefined> {
  return new Promise((resolve, reject) => {
    const proc = spawn(programFile("go"), ["install", "golang.org/x/tools/gopls@latest"], {
      env: childEnvironment({ extra: { GOBIN: bin } }),
      stdio: "ignore",
    })
    const timer = setTimeout(() => proc.kill(), GO_INSTALL_TIMEOUT_MS)
    proc.on("error", (error) => {
      clearTimeout(timer)
      reject(error)
    })
    proc.on("exit", (code) => {
      clearTimeout(timer)
      resolve(code === 0 ? path.join(bin, "gopls" + (process.platform === "win32" ? ".exe" : "")) : undefined)
    })
  })
}

interface Asset {
  readonly name?: string
  readonly browser_download_url?: string
}

interface Release {
  readonly tag_name?: string
  readonly assets?: readonly Asset[]
}

async function latestRelease(fetchImpl: typeof fetch, repo: string): Promise<Release | undefined> {
  const response = await fetchImpl(`https://api.github.com/repos/${repo}/releases/latest`, {
    signal: AbortSignal.timeout(GITHUB_TIMEOUT_MS),
  })
  if (!response.ok) return undefined
  const body: unknown = await response.json()
  return body && typeof body === "object" ? (body as Release) : undefined
}

/** The release asset's bytes, or undefined when the request fails or the body is empty. */
async function download(fetchImpl: typeof fetch, url: string): Promise<Buffer | undefined> {
  const response = await fetchImpl(url, { signal: AbortSignal.timeout(DOWNLOAD_TIMEOUT_MS) })
  if (!response.ok) return undefined
  const buffer = Buffer.from(await response.arrayBuffer())
  return buffer.byteLength === 0 ? undefined : buffer
}

/** Unpacks an archive into `dir` with the system tools; true when the tool succeeded. */
function unpack(archive: string, dir: string, kind: "zip" | "tar.gz" | "tar.xz"): Promise<boolean> {
  const tool =
    kind === "tar.xz"
      ? { command: process.platform === "win32" ? windowsSystemProgram("tar.exe") : "tar", args: ["-xf", path.relative(dir, archive)] }
      : extraction(archive, dir, kind)
  return new Promise((resolve) => {
    // Run inside `dir`: the Windows path of the tar tool takes a relative archive name (see ripgrep/release.ts).
    const proc = spawn(tool.command, tool.args, { cwd: dir, env: childEnvironment(), stdio: "ignore" })
    proc.on("error", () => resolve(false))
    proc.on("exit", (code) => resolve(code === 0))
  })
}

async function clangd(bin: string, fetchImpl: typeof fetch): Promise<string | undefined> {
  const ext = process.platform === "win32" ? ".exe" : ""
  // An earlier download: bin/clangd_<tag>/bin/clangd. The symlink bin/clangd is found by PATH lookup in the caller.
  const entries = await readdir(bin, { withFileTypes: true }).catch(() => [])
  for (const entry of entries) {
    if (!entry.isDirectory() || !entry.name.startsWith("clangd_")) continue
    const candidate = path.join(bin, entry.name, "bin", "clangd" + ext)
    if (existsSync(candidate)) return candidate
  }

  const release = await latestRelease(fetchImpl, "clangd/clangd")
  const tag = release?.tag_name
  const token = new Map<string, string>([
    ["darwin", "mac"],
    ["linux", "linux"],
    ["win32", "windows"],
  ]).get(process.platform)
  if (!release || !tag || !token) return undefined
  const valid = (item: Asset) => !!item.name && !!item.browser_download_url && item.name.includes(token) && item.name.includes(tag)
  const assets = release.assets ?? []
  const asset =
    assets.find((item) => valid(item) && item.name?.endsWith(".zip")) ??
    assets.find((item) => valid(item) && item.name?.endsWith(".tar.xz")) ??
    assets.find((item) => valid(item))
  if (!asset?.name || !asset.browser_download_url) return undefined
  const kind = asset.name.endsWith(".zip") ? "zip" : asset.name.endsWith(".tar.xz") ? "tar.xz" : undefined
  if (!kind) return undefined

  const data = await download(fetchImpl, asset.browser_download_url)
  if (!data) return undefined
  await mkdir(bin, { recursive: true })
  const archive = path.join(bin, asset.name)
  await writeFile(archive, data)
  const unpacked = await unpack(archive, bin, kind)
  await rm(archive, { force: true })
  if (!unpacked) return undefined

  const program = path.join(bin, "clangd_" + tag, "bin", "clangd" + ext)
  if (!existsSync(program)) return undefined
  if (process.platform !== "win32") await chmod(program, 0o755).catch(() => undefined)
  // A link for PATH lookups next time; not needed for this start, and Windows may refuse to make one.
  await unlink(path.join(bin, "clangd")).catch(() => undefined)
  await symlink(program, path.join(bin, "clangd")).catch(() => undefined)
  return program
}

async function luaLanguageServer(bin: string, fetchImpl: typeof fetch): Promise<string | undefined> {
  const platform = process.platform
  const arch = process.arch
  const ext = platform === "win32" ? "zip" : "tar.gz"
  const exe = platform === "win32" ? ".exe" : ""
  // The archive holds meta/ and locale/ next to bin/, so the program runs from its own extracted folder.
  const installDir = path.join(bin, `lua-language-server-${arch}-${platform}`)
  const installed = path.join(installDir, "bin", "lua-language-server" + exe)
  if (existsSync(installed)) return installed

  const supported = ["darwin-arm64", "darwin-x64", "linux-x64", "linux-arm64", "win32-x64", "win32-ia32"]
  if (!supported.includes(`${platform}-${arch}`)) return undefined
  const release = await latestRelease(fetchImpl, "LuaLS/lua-language-server")
  const tag = release?.tag_name
  if (!release || !tag) return undefined
  const name = `lua-language-server-${tag}-${platform}-${arch}.${ext}`
  const asset = (release.assets ?? []).find((item) => item.name === name)
  if (!asset?.browser_download_url) return undefined

  const data = await download(fetchImpl, asset.browser_download_url)
  if (!data) return undefined
  await mkdir(bin, { recursive: true })
  const archive = path.join(bin, name)
  await writeFile(archive, data)
  await rm(installDir, { recursive: true, force: true })
  await mkdir(installDir, { recursive: true })
  const unpacked = await unpack(archive, installDir, ext === "zip" ? "zip" : "tar.gz")
  await rm(archive, { force: true })
  if (!unpacked || !existsSync(installed)) return undefined
  if (platform !== "win32") await chmod(installed, 0o755).catch(() => undefined)
  return installed
}
