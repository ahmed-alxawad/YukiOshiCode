export * as ClaudeSDK from "./sdk.js"

import { execFile } from "node:child_process"
import { existsSync } from "node:fs"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { promisify } from "node:util"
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

const addedFile = () => path.join(userFolder(), "node_modules", PACKAGE, "sdk.mjs")

// Only a source checkout, which has the package as a development dependency, resolves it by name: the built program
// must never take a package of that name from a project folder.
const isBuilt = () => /\$bunfs|~BUN/.test(import.meta.url)

/** Whether the user still has to add the SDK before Claude can be used. */
export const needsAdding = () => isBuilt() && !existsSync(addedFile())

const ADD_TIMEOUT_MS = 180_000

/**
 * Adds the SDK to the user's own folder, after the user said yes. The program is its own package manager, so npm is not
 * needed. No package may run a script, and the copy of Claude Code that comes with the SDK is left out: YukiOshi runs
 * the one the user installed.
 */
export async function add() {
  const folder = userFolder()
  await mkdir(folder, { recursive: true })
  const args = ["add", "--cwd", folder, "--omit", "optional", "--ignore-scripts", "--exact", `${PACKAGE}@${VERSION}`]
  await promisify(execFile)(process.execPath, args, {
    cwd: folder,
    env: { ...process.env, BUN_BE_BUN: "1" },
    timeout: ADD_TIMEOUT_MS,
    windowsHide: true,
  }).catch((cause) => {
    throw new Error(`Adding ${PACKAGE} failed. Check the internet connection, or run: npm install --prefix "${folder}" ${PACKAGE}@${VERSION}`, { cause })
  })
}

export const importSdk = (): Promise<typeof import("@anthropic-ai/claude-agent-sdk")> => {
  const added = addedFile()
  return import(isBuilt() || existsSync(added) ? pathToFileURL(added).href : PACKAGE)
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
