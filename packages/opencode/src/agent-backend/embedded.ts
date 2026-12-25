import { Global } from "@yukioshi/core/global"
import { installEmbedded, type EmbeddedProgram } from "@yukioshi/agents"

export type EmbeddedBackend = EmbeddedProgram

/** The backend built into this program, or null when the build left it out (`--skip-agentd`). */
export const embeddedBackend = (): Promise<EmbeddedBackend | null> =>
  // @ts-expect-error - generated file at build time
  import("yukioshi-agentd.gen.ts")
    .then((module) => module.default as EmbeddedBackend | null)
    // Running from source has no generated module at all, which means the same as a build without it.
    .catch(() => null)

/**
 * Copies the embedded backend into the data folder and returns the path to run. The copy logic lives
 * in @yukioshi/agents, which the client uses too, so both check and write it the same way.
 */
export const extractBackend = (embedded: EmbeddedBackend, dataDir = Global.Path.data): Promise<string> =>
  installEmbedded(dataDir, embedded)
