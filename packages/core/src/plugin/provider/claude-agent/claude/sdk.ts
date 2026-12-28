export * as ClaudeSDK from "./sdk.js"

import { existsSync } from "node:fs"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { Global } from "@yukioshi/util/global"

// The SDK is Anthropic's, under its own terms ("all rights reserved"), so it is not part of YukiOshi Code: the user
// adds it. The name is put together at run time so that no build takes the package into the program.
const PACKAGE = ["@anthropic-ai", "claude-agent-sdk"].join("/")
const VERSION = "0.3.301"

/** Where the program looks for the SDK that the user added. */
export const userFolder = () => path.join(Global.Path.data, "claude-agent-sdk")

export const missingMessage = () =>
  `Claude Agent needs Anthropic's Claude Agent SDK, which is not included in YukiOshi Code (it is not open source). ` +
  `To add it yourself, run: npm install --prefix "${userFolder()}" ${PACKAGE}@${VERSION}`

export const importSdk = (): Promise<typeof import("@anthropic-ai/claude-agent-sdk")> => {
  const added = path.join(userFolder(), "node_modules", PACKAGE, "sdk.mjs")
  // Only a source checkout, which has the package as a development dependency, resolves it by name: the built program
  // must never take a package of that name from a project folder.
  const built = /\$bunfs|~BUN/.test(import.meta.url)
  return import(built || existsSync(added) ? pathToFileURL(added).href : PACKAGE)
}

// Loaded on first use, so yukioshi starts without loading the SDK.
let sdk: ReturnType<typeof importSdk> | undefined

export function load() {
  sdk ??= importSdk().catch((cause) => {
    // Let the next request try again, for example after the SDK is installed.
    sdk = undefined
    throw new Error(missingMessage(), { cause })
  })
  return sdk
}
