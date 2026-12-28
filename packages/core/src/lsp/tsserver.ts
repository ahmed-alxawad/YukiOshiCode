// The TypeScript server an untrusted project gets. The project's own typescript (in its node_modules) is project code,
// so it is never loaded there: the app's copy stands in, and no typescript server starts when that copy is missing.
// The language server does not pass --allowLocalPluginLoads to tsserver, so plugins named in the project's tsconfig
// are not loaded either.
import { createRequire } from "node:module"

export function ownTsserver(resolve: () => string | undefined = defaultResolve): string | undefined {
  return resolve()
}

function defaultResolve(): string | undefined {
  try {
    return createRequire(import.meta.url).resolve("typescript/lib/tsserver.js")
  } catch {
    return undefined
  }
}

/**
 * The initialization a typescript server gets in this project. Undefined means it must not start (untrusted and no
 * app copy of typescript available).
 */
export function typescriptInitialization(
  initialization: Readonly<Record<string, unknown>> | undefined,
  trusted: boolean,
  own: string | undefined = ownTsserver(),
): Readonly<Record<string, unknown>> | undefined {
  if (trusted) return initialization
  if (!own) return undefined
  return { ...initialization, tsserver: { path: own } }
}
