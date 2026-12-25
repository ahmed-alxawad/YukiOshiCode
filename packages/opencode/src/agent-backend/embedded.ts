import fs from "fs/promises"
import path from "path"
import { Global } from "@yukioshi/core/global"

export interface EmbeddedBackend {
  /** Where Bun placed the embedded program. It is not runnable in place, so it is copied out first. */
  file: string
  sha256: string
  version: string
}

/** The backend built into this program, or null when the build left it out (`--skip-agentd`). */
export const embeddedBackend = (): Promise<EmbeddedBackend | null> =>
  // @ts-expect-error - generated file at build time
  import("yukioshi-agentd.gen.ts")
    .then((module) => module.default as EmbeddedBackend | null)
    // Running from source has no generated module at all, which means the same as a build without it.
    .catch(() => null)

const sha256 = (bytes: Uint8Array) => new Bun.CryptoHasher("sha256").update(bytes).digest("hex")

/**
 * Copies the embedded backend into the data folder under a name that carries its hash, and returns
 * the path to run. Existing copies are checked, so a damaged file is replaced rather than run.
 */
export const extractBackend = async (embedded: EmbeddedBackend, dataDir = Global.Path.data): Promise<string> => {
  const bytes = new Uint8Array(await Bun.file(embedded.file).arrayBuffer())
  const digest = sha256(bytes)
  if (digest !== embedded.sha256) {
    throw new Error("the agent backend inside this program does not match its checksum; reinstall YukiOshi Code")
  }

  const dir = path.join(dataDir, "agents", "bin")
  const target = path.join(dir, `yukioshi-agentd-${digest.slice(0, 16)}${process.platform === "win32" ? ".exe" : ""}`)
  const existing = await fs.readFile(target).catch(() => undefined)
  if (existing && sha256(existing) === digest) return target

  await fs.mkdir(dir, { recursive: true, mode: 0o700 })
  // Written under a temporary name and renamed, so a crash never leaves a half-written program behind.
  const temporary = `${target}.${process.pid}.tmp`
  await fs.writeFile(temporary, bytes, { mode: 0o755 })
  await fs.rename(temporary, target)
  return target
}
