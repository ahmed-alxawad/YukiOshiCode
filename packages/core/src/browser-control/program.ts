import { createHash, randomUUID } from "node:crypto"
import { chmod, mkdir, readFile, rename, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { Context } from "effect"

/** The browser program a build embeds: its file, its SHA-256 and its version. */
export interface EmbeddedBrowser {
  readonly file: string
  readonly sha256: string
  readonly version: string
}

/**
 * Which browser program this build runs: the one named explicitly (YUKIOSHI_BROWSER, tests and development), else the
 * copy the build embeds. The cli provides it, with the data folder the copy is unpacked into. Undefined means no build
 * information was given, and the program is looked up in PATH.
 */
export interface Program {
  readonly embedded: EmbeddedBrowser | null
  readonly dataDir: string
}

export const Program = Context.Reference<Program | undefined>("@yukioshi/BrowserControl/Program", {
  defaultValue: () => undefined,
})

const sha256Hex = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")

async function hashOf(file: string): Promise<string | undefined> {
  return readFile(file).then(sha256Hex, () => undefined)
}

/**
 * Unpacks the embedded browser program into a private folder of the data folder and returns its path. The copy is checked
 * by hash before every use, and a copy that is wrong is replaced. A file that does not match its checksum is an error:
 * the browser is then not offered, and nothing else is run in its place.
 */
export async function installBrowser(dataDir: string, embedded: EmbeddedBrowser): Promise<string> {
  const binDir = path.join(dataDir, "browser", "bin")
  await mkdir(binDir, { recursive: true, mode: 0o700 })
  const target = path.join(binDir, `yukioshi-browser-${embedded.sha256.slice(0, 16)}${path.extname(embedded.file)}`)
  if ((await hashOf(target)) === embedded.sha256) return target
  const bytes = await readFile(embedded.file).catch(() => {
    throw new Error("Cannot read the browser program inside this YukiOshi Code build. Reinstall it.")
  })
  if (sha256Hex(bytes) !== embedded.sha256) {
    throw new Error("The browser program inside this YukiOshi Code build does not match its checksum. Reinstall YukiOshi Code.")
  }
  // Written beside the target and renamed into place, so two processes never see a half-written copy.
  const temporary = `${target}.${process.pid}.${randomUUID()}.tmp`
  await writeFile(temporary, bytes)
  await chmod(temporary, 0o755)
  try {
    await rename(temporary, target)
  } catch (cause) {
    await rm(temporary, { force: true })
    if ((await hashOf(target)) === embedded.sha256) return target
    throw new Error(`Cannot write the browser program to ${target}. Check the disk and its permissions.`, { cause })
  }
  return target
}
