// The search tests run the real rg and may not reach the network, and the runners have none. Installs the release the
// program itself pins, checked against the same hash, and puts it on PATH for the following steps.
import { createHash } from "node:crypto"
import { appendFileSync, mkdirSync } from "node:fs"
import path from "node:path"
import { extraction, PLATFORM, VERSION } from "../../packages/core/src/ripgrep/release"

const config = PLATFORM[`${process.arch}-${process.platform}` as keyof typeof PLATFORM]
const root = process.env.RUNNER_TEMP
const paths = process.env.GITHUB_PATH
if (!config || !root || !paths) throw new Error("install-ripgrep runs on a GitHub runner with a pinned ripgrep")

const filename = `ripgrep-${VERSION}-${config.platform}.${config.extension}`
const response = await fetch(`https://github.com/BurntSushi/ripgrep/releases/download/${VERSION}/${filename}`)
if (!response.ok) throw new Error(`could not download ${filename}: HTTP ${response.status}`)
const bytes = new Uint8Array(await response.arrayBuffer())
const actual = createHash("sha256").update(bytes).digest("hex")
if (actual !== config.sha256) throw new Error(`${filename}: expected SHA-256 ${config.sha256}, got ${actual}`)

const directory = path.join(root, "ripgrep")
mkdirSync(directory, { recursive: true })
const archive = path.join(directory, filename)
await Bun.write(archive, bytes)
const command = extraction(archive, directory, config.extension)
const result = Bun.spawnSync([command.command, ...command.args], {
  cwd: directory,
  stdout: "inherit",
  stderr: "inherit",
})
if (result.exitCode !== 0) throw new Error(`could not extract ${filename}`)
appendFileSync(paths, path.join(directory, `ripgrep-${VERSION}-${config.platform}`) + "\n")
