// Runs the fake backend as a program, so that connect() can start one the way it starts the real
// one: `fake-backend.ts --data-dir <folder>`. FAKE_PROTOCOL changes the protocol it speaks.
import { PROTOCOL_VERSION } from "../../src/protocol"
import { socketPath } from "../../src/socket"
import { startFakeBackend } from "../../src/testing"

const dataDir = process.argv[process.argv.indexOf("--data-dir") + 1] ?? ""
const backend = await startFakeBackend({
  socket: socketPath(dataDir),
  protocol: Number(process.env.FAKE_PROTOCOL ?? PROTOCOL_VERSION),
  hidesFolders: process.env.FAKE_HIDES !== "0",
  handlers: {
    "agents.list": () => [{ pid: process.pid }],
    "job.list": () => JSON.parse(process.env.FAKE_JOBS ?? "[]") as unknown[],
  },
})
// Like the real backend, SIGTERM closes the socket before the process ends.
process.on("SIGTERM", () => void backend.close().then(() => process.exit(0)))
await backend.done
process.exit(0)
