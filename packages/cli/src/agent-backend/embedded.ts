import { installEmbedded, type EmbeddedProgram } from "@yukioshi/agents"
import bundled from "./bundled"
import bundledBrowser from "./bundled-browser"
import bundledSandboxHelper from "./bundled-sandbox-helper"

export type EmbeddedBackend = EmbeddedProgram

/** The backend built into this program, or null when the build left it out (`--skip-agentd`). */
export const embeddedBackend: EmbeddedBackend | null = bundled

/** The browser program built into this program, or null when the build left it out (`--skip-agentd`). */
export const embeddedBrowser: { readonly file: string; readonly sha256: string; readonly version: string } | null = bundledBrowser

/** The command sandbox helper built into a Windows program, or null. Not the launcher of agent jobs. */
export const embeddedSandboxHelper: { readonly file: string; readonly sha256: string } | null = bundledSandboxHelper

/**
 * Copies the embedded backend into the data folder and returns the path to run. The copy logic lives in
 * @yukioshi/agents, which the client uses too, so both check and write it the same way.
 */
export const extractBackend = (embedded: EmbeddedBackend, dataDir: string): Promise<string> =>
  installEmbedded(dataDir, embedded)
