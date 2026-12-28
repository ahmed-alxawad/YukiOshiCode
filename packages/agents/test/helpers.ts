import { chmodSync, writeFileSync } from "node:fs"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Connection } from "../src/connection"
import { PROTOCOL_VERSION } from "../src/protocol"
import { ensureAgentsDir, socketPath } from "../src/socket"

export async function makeDataDir(): Promise<string> {
  const dataDir = await mkdtemp(join(tmpdir(), "yo-agents-"))
  await ensureAgentsDir(dataDir)
  return dataDir
}

export async function removeDataDir(dataDir: string): Promise<void> {
  await rm(dataDir, { recursive: true, force: true })
}

/**
 * A program that runs the fake backend: connect() can start it like the real one.
 * It is a #!/bin/sh file, so it cannot run on Windows: tests that call it are skipped there
 * (test.skipIf(process.platform === "win32")).
 */
export function fakeProgram(dataDir: string): string {
  const fixture = join(import.meta.dir, "fixtures", "fake-backend.ts")
  const script = join(dataDir, "fake-yukioshi-agentd")
  writeFileSync(script, `#!/bin/sh\nexec "${process.execPath}" "${fixture}" "$@"\n`)
  chmodSync(script, 0o755)
  return script
}

/** Stops a backend that a test started with fakeProgram. */
export async function finishStartedBackend(dataDir: string): Promise<void> {
  const connection = await Connection.open(socketPath(dataDir), 1000)
  await connection.call("hello", { protocol_version: PROTOCOL_VERSION }, { timeoutMs: 5000 })
  await connection.call("server.finish", {}, { timeoutMs: 5000 })
  connection.close()
}
