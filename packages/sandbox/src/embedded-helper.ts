/**
 * The command sandbox helper (crates/windows-sandbox) that a Windows build carries inside itself, for an installation
 * that has no copy beside the program: the updater of 0.4.2 installs only the program.
 *
 * It is not the launcher of agent jobs, which the backend finds beside itself as `yukioshi-sandbox-windows.exe`. This
 * copy has a folder and a name of its own, so the two cannot be taken for each other. The name holds the hash, so a
 * copy of another release that still runs never has to be replaced.
 */
import { createHash, randomUUID } from "node:crypto"
import { mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
import path from "node:path"

export interface EmbeddedHelper {
  /** Where the copy is unpacked to. Nothing is there until `install` ran. */
  readonly path: string
  /** Whether the unpacked copy is there and matches its checksum. */
  readonly intact: () => boolean
  /** Unpacks the copy unless it is intact. Throws when it cannot put a checked copy there. */
  readonly install: () => void
}

const PREFIX = "yukioshi-command-sandbox-"

let registered: EmbeddedHelper | undefined

export const embeddedHelper = () => registered

/** Called once at start by the program that carries the helper. Writes nothing. */
export function setEmbeddedHelper(
  source: { readonly file: string; readonly sha256: string } | null,
  dataDir: string,
) {
  registered = source ? unpacking(source, path.join(dataDir, "sandbox-helper")) : undefined
}

export function unpacking(source: { readonly file: string; readonly sha256: string }, folder: string): EmbeddedHelper {
  const name = `${PREFIX}${source.sha256.slice(0, 16)}.exe`
  const target = path.join(folder, name)
  const hash = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")
  const intact = () => {
    try {
      return hash(readFileSync(target)) === source.sha256
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return false
      throw error
    }
  }
  return {
    path: target,
    intact,
    install() {
      if (intact()) return
      const bytes = readFileSync(source.file)
      if (hash(bytes) !== source.sha256) {
        throw new Error("The sandbox helper inside this YukiOshi Code build does not match its checksum. Reinstall it.")
      }
      mkdirSync(folder, { recursive: true, mode: 0o700 })
      const temporary = `${target}.${randomUUID()}.tmp`
      try {
        writeFileSync(temporary, bytes, { mode: 0o755 })
      } catch (cause) {
        // A full disk leaves part of the file behind.
        rmSync(temporary, { force: true })
        throw new Error(`Cannot write the sandbox helper to ${target}.`, { cause })
      }
      try {
        renameSync(temporary, target)
      } catch (cause) {
        rmSync(temporary, { force: true })
        // Another session put it there first, and runs it.
        if (!intact()) throw new Error(`Cannot write the sandbox helper to ${target}.`, { cause })
      }
      for (const old of readdirSync(folder)) {
        if (!old.startsWith(PREFIX) || old === name || old.endsWith(".tmp")) continue
        try {
          rmSync(path.join(folder, old), { force: true })
        } catch {
          // It still runs. A later release deletes it.
        }
      }
    },
  }
}
