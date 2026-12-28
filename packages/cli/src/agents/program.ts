// Which agent backend program this build runs, for the core background agents service. Explicit from
// YUKIOSHI_AGENTD (tests and development), else the copy built into this program. A build without one gives
// an unset program (no explicit one and no embedded copy), and the feature then stays off.
import type { Program } from "@yukioshi/core/background-agents/backend"
import { Global } from "@yukioshi/util/global"
import { embeddedBackend } from "../agent-backend/embedded"

export function backendProgram(env: NodeJS.ProcessEnv = process.env): Program {
  const explicit = env.YUKIOSHI_AGENTD
  return {
    ...(explicit ? { explicit } : {}),
    embedded: embeddedBackend,
    dataDir: Global.Path.data,
  }
}
