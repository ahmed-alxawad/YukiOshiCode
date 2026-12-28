// Installs a YukiOshi release over a running binary: downloads the archive GitHub carries for this machine,
// verifies it against the release's SHA256SUMS (and its signature once a key is set), checks that the new
// binary works, keeps the old one as `<binary>.old`, and swaps the new one in.
import { execFile, spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import fs from "node:fs"
import fsp from "node:fs/promises"
import path from "node:path"
import { promisify } from "node:util"
import { releaseBaseUrl } from "@yukioshi/util/release-source"
import { checkSums } from "./release-key"
import { childEnvironment } from "@yukioshi/util/child-env"
import { windowsSystemProgram } from "@yukioshi/util/windows-system-program"

export { GITHUB_REPOSITORY, releaseBaseUrl, testReleaseBaseUrl } from "@yukioshi/util/release-source"

/** SHA256SUMS lists a dozen files; anything bigger is not a real one. */
const MAX_SUMS_BYTES = 1024 * 1024
// Not spawnSync: the terminal interface runs in this process and must stay responsive during an update.
const exec = promisify(execFile)

/** True when this process may replace its own binary: both the file and its folder are writable. */
export function canReplace(execPath: string) {
  try {
    fs.accessSync(path.dirname(execPath), fs.constants.W_OK)
    fs.accessSync(execPath, fs.constants.W_OK)
    return true
  } catch {
    return false
  }
}

/** The release archive name for a platform, matching the names the `install` script downloads. */
export function assetName(input: { platform: NodeJS.Platform; arch: string; musl: boolean; baseline: boolean }) {
  const os = input.platform === "win32" ? "windows" : input.platform
  if (os !== "linux" && os !== "darwin" && os !== "windows") return undefined
  if (input.arch !== "x64" && input.arch !== "arm64") return undefined
  let target = `${os}-${input.arch}`
  if (input.baseline && input.arch === "x64") target += "-baseline"
  if (input.musl && os === "linux") target += "-musl"
  return `yukioshi-${target}${os === "linux" ? ".tar.gz" : ".zip"}`
}

function commandOutput(cmd: string, args: string[]) {
  try {
    const result = spawnSync(cmd, args, { encoding: "utf8", env: childEnvironment(), timeout: 5_000 })
    return `${result.stdout ?? ""}${result.stderr ?? ""}`
  } catch {
    return ""
  }
}

/** The release archive for this machine, detected the same way the `install` script does. */
export function detectAsset() {
  const platform = process.platform
  let arch: string = process.arch
  if (
    platform === "darwin" &&
    arch === "x64" &&
    commandOutput("sysctl", ["-n", "sysctl.proc_translated"]).trim() === "1"
  )
    arch = "arm64"
  let musl = false
  if (platform === "linux") {
    musl = fs.existsSync("/etc/alpine-release") || /musl/i.test(commandOutput("ldd", ["--version"]))
  }
  let baseline = false
  if (arch === "x64" && platform === "linux") {
    try {
      baseline = !/\bavx2\b/i.test(fs.readFileSync("/proc/cpuinfo", "utf8"))
    } catch {}
  }
  if (arch === "x64" && platform === "darwin")
    baseline = commandOutput("sysctl", ["-n", "hw.optional.avx2_0"]).trim() !== "1"
  return assetName({ platform, arch, musl, baseline })
}

/** The SHA-256 listed for `asset` in a SHA256SUMS file, or undefined when it is not listed. */
export function checksumFor(sums: string, asset: string) {
  for (const line of sums.split(/\r?\n/)) {
    const match = line.trim().match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/)
    if (match && match[2].trim() === asset) return match[1].toLowerCase()
  }
  return undefined
}

export class UpdateError extends Error {}

async function download(fetcher: typeof fetch, url: string, timeoutMs: number) {
  const response = await fetcher(url, { signal: AbortSignal.timeout(timeoutMs), redirect: "follow" }).catch(
    (error: unknown) => {
      throw new UpdateError(`could not download ${url}: ${error instanceof Error ? error.message : String(error)}`)
    },
  )
  if (!response.ok) throw new UpdateError(`could not download ${url} (HTTP ${response.status})`)
  return response
}

const GIB = 1024 * 1024 * 1024

/** The largest archive accepted: 1 GiB, or 3x the current binary when that is known (but at least 64 MiB). */
export function downloadLimit(previousSize?: number) {
  if (!previousSize) return GIB
  return Math.min(GIB, Math.max(3 * previousSize, 64 * 1024 * 1024))
}

/** Reads a response body, aborting as soon as it grows past `limit` bytes instead of after it is all in memory. */
async function readLimited(response: Response, limit: number, name: string) {
  const tooBig = () =>
    new UpdateError(
      `${name} is larger than the ${Math.round(limit / 1024 / 1024)} MiB limit for an update download; refusing it`,
    )
  const declared = Number(response.headers.get("content-length"))
  if (Number.isFinite(declared) && declared > limit) {
    void response.body?.cancel().catch(() => {})
    throw tooBig()
  }
  const chunks: Uint8Array[] = []
  let total = 0
  const reader = response.body?.getReader()
  if (!reader) return new Uint8Array(await response.arrayBuffer())
  for (;;) {
    const { done, value } = await reader.read().catch((error: unknown) => {
      throw new UpdateError(`the download of ${name} failed: ${error instanceof Error ? error.message : String(error)}`)
    })
    if (done) break
    total += value.byteLength
    if (total > limit) {
      void reader.cancel().catch(() => {})
      throw tooBig()
    }
    chunks.push(value)
  }
  const out = new Uint8Array(total)
  let offset = 0
  for (const chunk of chunks) {
    out.set(chunk, offset)
    offset += chunk.byteLength
  }
  return out
}

export type SwapOps = {
  link: (existing: string, target: string) => Promise<void>
  copyFile: (from: string, to: string) => Promise<void>
  rename: (from: string, to: string) => Promise<void>
  rm: (target: string) => Promise<void>
}

const realOps: SwapOps = {
  link: (a, b) => fsp.link(a, b),
  copyFile: (a, b) => fsp.copyFile(a, b),
  rename: (a, b) => fsp.rename(a, b),
  rm: (a) => fsp.rm(a, { force: true }),
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error))

const STAGED_PREFIX = ".yukioshi.new."

/**
 * Removes backups a running Windows process kept from being deleted earlier, and staged binaries
 * (`.yukioshi.new.<pid>`) left by an update that crashed; failures are ignored.
 */
export async function cleanStaleBackups(execPath: string, ops: Partial<SwapOps> = {}) {
  const rm = ops.rm ?? realOps.rm
  const dir = path.dirname(execPath)
  const prefix = `${path.basename(execPath)}.old.`
  const names = await fsp.readdir(dir).catch(() => [] as string[])
  for (const name of names)
    if (name.startsWith(prefix) || name.startsWith(STAGED_PREFIX)) await rm(path.join(dir, name)).catch(() => {})
}

/** Marker for a binary that was installed but has not run yet: `<workDir>/unverified-install.json`. */
const unverifiedFile = (workDir: string) => path.join(workDir, "unverified-install.json")

function readUnverified(workDir: string, execPath: string) {
  try {
    const parsed = JSON.parse(fs.readFileSync(unverifiedFile(workDir), "utf8"))
    return parsed?.execPath === execPath && typeof parsed.version === "string" ? (parsed.version as string) : undefined
  } catch {
    return undefined
  }
}

/** Called by a running binary: if it is the one the last update installed, it has proven it starts. */
export function markVerified(workDir: string, execPath: string, runningVersion: string) {
  if (readUnverified(workDir, execPath) !== runningVersion) return
  fs.rmSync(unverifiedFile(workDir), { force: true })
}

/**
 * Puts `staged` in place of `execPath`, keeping the previous binary as `<execPath>.old`.
 * Linux and macOS: the backup is a hard link (or copy) made first, then the new binary is renamed
 * over `execPath` in a single atomic rename, so `execPath` always exists and always works.
 * Windows cannot rename over a running exe, so the old one is moved aside first; if putting the new
 * one in place fails it is moved back, and if that fails too the error says how to restore it.
 */
export async function swapBinary(input: {
  execPath: string
  staged: string
  windows: boolean
  /** Leave the existing `<execPath>.old` alone: the binary being replaced was never verified. */
  keepBackup?: boolean
  ops?: Partial<SwapOps>
}) {
  const ops = { ...realOps, ...input.ops }
  const { execPath, staged } = input
  let backup = `${execPath}.old`
  if (!input.windows) {
    if (!input.keepBackup) {
      await ops.rm(backup).catch(() => {})
      await ops
        .link(execPath, backup)
        .catch(() => ops.copyFile(execPath, backup))
        .catch((error: unknown) => {
          throw new UpdateError(`could not keep a backup of the current binary: ${message(error)}`)
        })
    }
    await ops.rename(staged, execPath).catch((error: unknown) => {
      throw new UpdateError(`could not put the new binary in place: ${message(error)}`)
    })
    return
  }
  // The old backup may be a binary that is still running; Windows then refuses to delete it. Skip it
  // (it is cleaned up at the next update) and use a name of its own.
  let stuck = false
  if (!input.keepBackup)
    await ops.rm(backup).catch(() => {
      stuck = true
    })
  if (input.keepBackup || stuck || fs.existsSync(backup)) backup = `${execPath}.old.${process.pid}`
  await ops.rename(execPath, backup).catch((error: unknown) => {
    throw new UpdateError(`could not move the current binary aside: ${message(error)}`)
  })
  // Between the two renames nothing is at execPath: any failure here must put the old binary back.
  try {
    await ops.rename(staged, execPath)
  } catch (error) {
    let restored = false
    for (let attempt = 0; attempt < 3 && !restored; attempt++) {
      if (attempt) await new Promise((resolve) => setTimeout(resolve, 100 * attempt))
      restored = await ops.rename(backup, execPath).then(
        () => true,
        () => false,
      )
    }
    throw new UpdateError(
      `could not put the new binary in place: ${message(error)}` +
        (restored ? "" : `; to go back, rename ${backup} to ${execPath}`),
    )
  }
}

const SANDBOX_HELPER_FILES = ["exe", "LICENSE", "NOTICE"].map((kind) => `yukioshi-sandbox-windows.${kind}`)

/**
 * Takes the Windows sandbox helper and its licence files from an unpacked release. A running helper cannot be
 * overwritten on Windows, only renamed.
 */
export async function installSandboxHelper(from: string, to: string, ops: Partial<SwapOps> = {}) {
  const { rm, rename, copyFile } = { ...realOps, ...ops }
  for (const name of SANDBOX_HELPER_FILES) {
    const source = path.join(from, name)
    if (!fs.existsSync(source)) continue
    const target = path.join(to, name)
    let old = `${target}.old`
    await rm(old).catch((error: NodeJS.ErrnoException) => {
      if (error.code !== "ENOENT") old = `${target}.old.${process.pid}`
    })
    const present = fs.existsSync(target)
    if (present) await rename(target, old)
    await copyFile(source, target).catch(async (error: unknown) => {
      if (present) await rename(old, target)
      throw error
    })
  }
}

/**
 * Where the licence files belong for a program in `binDir`: beside the bin folder of the install scripts. Any
 * other place (such as ~/.local/bin) is shared with other programs and gets none.
 */
export function licensePaths(binDir: string) {
  const home = path.dirname(binDir)
  if (path.basename(binDir) !== "bin" || path.basename(home) !== ".yukioshi") return []
  return ["LICENSE", "THIRD-PARTY-NOTICES.md"].map((name) => path.join(home, name))
}

/** Takes the licence files from an unpacked release; older releases have none. */
async function installLicenses(from: string, binDir: string) {
  for (const target of licensePaths(binDir)) {
    const source = path.join(from, path.basename(target))
    if (fs.existsSync(source)) await fsp.copyFile(source, target)
  }
}

/**
 * Downloads release `version`, verifies it against SHA256SUMS, checks that the new binary starts and
 * reports `version`, then replaces `execPath` with it and keeps the previous binary as `<execPath>.old`.
 * Throws UpdateError and leaves `execPath` untouched on any failure before the swap.
 */
export async function installRelease(input: {
  version: string
  asset: string
  execPath: string
  workDir: string
  baseUrl?: string
  fetch?: typeof fetch
  timeoutMs?: number
  maxBytes?: number
  ops?: Partial<SwapOps>
  /** Overrides the embedded release key and signing cutoff (tests). */
  signing?: { key?: string; requiredFrom?: string }
  /** Called with a note when the release is allowed without a signature. */
  warn?: (message: string) => void
}) {
  const fetcher = input.fetch ?? fetch
  const timeoutMs = input.timeoutMs ?? 10 * 60_000
  const base = `${input.baseUrl ?? releaseBaseUrl()}/releases/download/v${input.version}`
  const windows = input.asset.startsWith("yukioshi-windows-")
  await cleanStaleBackups(input.execPath, input.ops)

  const sumsResponse = await download(fetcher, `${base}/SHA256SUMS`, timeoutMs).catch((error: unknown) => {
    throw new UpdateError(
      `the release has no SHA256SUMS to verify the download with (${error instanceof Error ? error.message : String(error)})`,
    )
  })
  const sumsBytes = await readLimited(sumsResponse, MAX_SUMS_BYTES, "SHA256SUMS")
  const sigResponse = await fetcher(`${base}/SHA256SUMS.sig`, {
    signal: AbortSignal.timeout(timeoutMs),
    redirect: "follow",
  }).catch((error: unknown) => {
    throw new UpdateError(
      `could not download ${base}/SHA256SUMS.sig: ${error instanceof Error ? error.message : String(error)}`,
    )
  })
  if (!sigResponse.ok && sigResponse.status !== 404)
    throw new UpdateError(`could not download ${base}/SHA256SUMS.sig (HTTP ${sigResponse.status})`)
  try {
    const check = checkSums({
      sums: sumsBytes,
      signature: sigResponse.ok ? await readLimited(sigResponse, 4096, "SHA256SUMS.sig") : undefined,
      version: input.version,
      ...input.signing,
    })
    if (check === "unsigned-allowed") input.warn?.("this release has no SHA256SUMS.sig; installing it unsigned")
  } catch (error) {
    throw new UpdateError(error instanceof Error ? error.message : String(error))
  }
  const expected = checksumFor(new TextDecoder().decode(sumsBytes), input.asset)
  if (!expected) throw new UpdateError(`${input.asset} is not listed in the release's SHA256SUMS`)

  const previousSize = await fsp.stat(input.execPath).then(
    (stat) => stat.size,
    () => undefined,
  )
  const limit = input.maxBytes ?? downloadLimit(previousSize)
  const archive = await readLimited(await download(fetcher, `${base}/${input.asset}`, timeoutMs), limit, input.asset)
  const actual = createHash("sha256").update(archive).digest("hex")
  if (actual !== expected) throw new UpdateError(`${input.asset} does not match its SHA256SUMS checksum`)

  await fsp.mkdir(input.workDir, { recursive: true })
  const tmp = await fsp.mkdtemp(path.join(input.workDir, "update-"))
  const binDir = path.dirname(input.execPath)
  const staged = path.join(binDir, `${STAGED_PREFIX}${process.pid}${windows ? ".exe" : ""}`)
  try {
    const archivePath = path.join(tmp, input.asset)
    await fsp.writeFile(archivePath, archive)
    const extractDir = path.join(tmp, "out")
    await fsp.mkdir(extractDir)
    // GNU tar on Linux reads the .tar.gz; macOS and Windows ship bsdtar, which also reads the .zip.
    // On Windows the System32 bsdtar: a bare "tar" is looked up in the current folder first.
    const tar = process.platform === "win32" ? windowsSystemProgram("tar.exe") : "tar"
    await exec(tar, [input.asset.endsWith(".tar.gz") ? "-xzf" : "-xf", archivePath, "-C", extractDir], {
      env: childEnvironment(),
      timeout: 120_000,
    }).catch((error: unknown) => {
      throw new UpdateError(`could not unpack ${input.asset}: ${message(error).trim()}`)
    })
    const extracted = path.join(extractDir, windows ? "yukioshi.exe" : "yukioshi")
    if (!fs.existsSync(extracted)) throw new UpdateError(`${input.asset} does not contain a yukioshi binary`)

    await fsp.copyFile(extracted, staged)
    await fsp.chmod(staged, 0o755)
    const reported = await exec(staged, ["--version"], { env: childEnvironment(), timeout: 60_000 }).then(
      (result) => result.stdout.trim(),
      (error: unknown) => message(error),
    )
    if (reported !== input.version)
      throw new UpdateError(
        `the new binary failed its start check (expected ${input.version}, got ${JSON.stringify(reported)})`,
      )
    // --version can work in a binary that is broken at runtime; `debug config` loads the whole app
    // without the network. An empty state directory keeps it from asking an older background service.
    await exec(staged, ["debug", "config"], {
      timeout: 60_000,
      cwd: tmp,
      env: { ...childEnvironment(), XDG_STATE_HOME: path.join(tmp, "state") },
    }).catch((error: unknown) => {
      throw new UpdateError(
        `the new binary starts but failed a real command (\`debug config\`: ${message(error).trim().slice(-300)})`,
      )
    })

    // A binary installed by an earlier update that has not run since is not a known-good fallback.
    const keepBackup =
      readUnverified(input.workDir, input.execPath) !== undefined && fs.existsSync(`${input.execPath}.old`)
    await swapBinary({ execPath: input.execPath, staged, windows, keepBackup, ops: input.ops })
    // The update stands without it: commands then ask for permission, as they do without a sandbox.
    if (windows)
      await installSandboxHelper(extractDir, binDir, input.ops).catch((error: unknown) =>
        input.warn?.(`could not update the Windows sandbox helper: ${message(error)}; reinstall YukiOshi Code`),
      )
    await installLicenses(extractDir, binDir).catch((error: unknown) =>
      input.warn?.(`could not update the licence files: ${message(error)}`),
    )
    await fsp
      .writeFile(unverifiedFile(input.workDir), JSON.stringify({ execPath: input.execPath, version: input.version }))
      .catch(() => {})
  } finally {
    await fsp.rm(staged, { force: true }).catch(() => {})
    await fsp.rm(tmp, { recursive: true, force: true }).catch(() => {})
  }
}
