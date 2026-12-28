#!/usr/bin/env bun

import { verifyNoVendorCode } from "./vendor-code"
import { $ } from "bun"
import { createHash } from "node:crypto"
import { mkdir, rm } from "fs/promises"
import { existsSync, readFileSync } from "fs"
import path from "path"
import { Script } from "@yukioshi/script"
import { embed } from "@yukioshi/script/highlights"
import { createSolidTransformPlugin } from "@opentui/solid/bun-plugin"
import type { BunPlugin } from "bun"
import pkg from "../package.json"
import { discoverPluginRuntimeSpecifiers, pluginRuntimeLoaderCode } from "@yukioshi/plugin/runtime-modules"
import { buildAppArchive } from "./app-assets"
import { archiveRelease } from "./archive"
import { verifyArtifact, verifySimulationGraph } from "./verify-artifact"
import { resolveOpencodePty } from "./opencode-pty"
import { resolveRipgrep } from "./ripgrep"
import { NativeArch } from "../../../script/native-arch"
import { bundledModelsSnapshot, modelsSnapshotPlugin } from "../../core/script/models-snapshot"

const dir = path.resolve(import.meta.dirname, "..")
const binary = "yukioshi"
const outdir = path.resolve(
  dir,
  process.argv.find((arg) => arg.startsWith("--outdir="))?.slice("--outdir=".length) ?? "dist",
)
if (outdir === dir) throw new Error("--outdir must not be the package directory")
process.chdir(dir)

await rm(outdir, { recursive: true, force: true })

const singleFlag = process.argv.includes("--single")
const baselineFlag = process.argv.includes("--baseline")
const requestedTarget = process.env.YUKIOSHI_TARGET
const skipInstall = process.argv.includes("--skip-install")
const skipWebUi = process.argv.includes("--skip-web-ui")
// Also writes the archives a GitHub release carries.
const release = process.env.YUKIOSHI_RELEASE === "1"
// For builds without network access that put their own rg on PATH, such as Nix.
const skipRipgrep = process.argv.includes("--skip-ripgrep")
// A local build without the agent backend (a checkout without crates/, or no Rust) still works: the program reports the
// backend as unavailable. A release build may not leave it out.
const skipAgentdFlag = process.argv.includes("--skip-agentd")
const solidPlugin = createSolidTransformPlugin()
const highlights = Script.preview ? undefined : embed(process.env.YUKIOSHI_RELEASE_NOTES)
const releaseAssets = new Map<string, Promise<Map<string, string>>>()
const modelsSnapshot = modelsSnapshotPlugin(await bundledModelsSnapshot())

const allTargets: {
  os: string
  arch: "arm64" | "x64"
  abi?: "musl"
  avx2?: false
}[] = [
  { os: "linux", arch: "arm64" },
  { os: "linux", arch: "x64" },
  { os: "linux", arch: "x64", avx2: false },
  { os: "linux", arch: "arm64", abi: "musl" },
  { os: "linux", arch: "x64", abi: "musl" },
  { os: "linux", arch: "x64", abi: "musl", avx2: false },
  { os: "darwin", arch: "arm64" },
  { os: "darwin", arch: "x64" },
  { os: "darwin", arch: "x64", avx2: false },
  { os: "win32", arch: "arm64" },
  { os: "win32", arch: "x64" },
  { os: "win32", arch: "x64", avx2: false },
]

const targets =
  requestedTarget !== undefined
    ? allTargets.filter((item) => targetName(item) === `${binary}-${requestedTarget}`)
    : singleFlag
      ? allTargets.filter((item) => {
          if (item.os !== process.platform || item.arch !== process.arch) return false
          if (item.abi !== undefined) return false
          if (item.arch === "arm64") return true
          return baselineFlag ? item.avx2 === false : item.avx2 !== false
        })
      : allTargets
if (!targets.length) throw new Error(`Unknown build target: ${requestedTarget}`)

// The agent backend (crates/agentd) is built separately and placed in packages/cli/agentd, one static file per OS and
// architecture. Every Linux target embeds the static musl build. The Rust workspace may be missing from a checkout:
// then a local build passes --skip-agentd and leaves the backend out, which the program reports as unavailable.
const agentdDir = path.join(dir, "agentd")
const agentdKey = (item: { os: string; arch: string }) => `${item.os === "win32" ? "windows" : item.os}-${item.arch}`
const agentdFile = (key: string) =>
  path.join(agentdDir, `yukioshi-agentd-${key}${key.startsWith("windows") ? ".exe" : ""}`)
// The browser program (crates/agent-browser) goes into every build; the Windows launcher of the jobs (crates/agent-sandbox)
// only into the Windows ones. Both sit in the same folder under the same key scheme.
const browserFile = (key: string) =>
  path.join(agentdDir, `yukioshi-browser-${key}${key.startsWith("windows") ? ".exe" : ""}`)
const launcherFile = (key: string) => path.join(agentdDir, `yukioshi-sandbox-windows-${key}.exe`)
const backendManifest = path.join(dir, "../../crates/Cargo.toml")
const backendVersion = existsSync(backendManifest)
  ? readFileSync(backendManifest, "utf8").match(/\[workspace\.package\][^[]*?^version = "([^"]+)"/m)?.[1]
  : undefined

// The module src/agent-backend/bundled.ts is replaced at bundle time by this file, its SHA-256 and its version. Without
// the backend it stays `null`, which is what running from source gives too.
async function agentdModule(key: string | undefined) {
  if (!key) return "export default null"
  if (!backendVersion) throw new Error("crates/Cargo.toml has no version under [workspace.package]")
  const file = agentdFile(key)
  const sha256 = createHash("sha256").update(await Bun.file(file).bytes()).digest("hex")
  const launcher = key.startsWith("windows") ? launcherFile(key) : undefined
  const launcherSha = launcher ? createHash("sha256").update(await Bun.file(launcher).bytes()).digest("hex") : undefined
  return [
    `import file from ${JSON.stringify(file)} with { type: "file" };`,
    ...(launcher ? [`import launcher from ${JSON.stringify(launcher)} with { type: "file" };`] : []),
    `export default { file, sha256: ${JSON.stringify(sha256)}, version: ${JSON.stringify(backendVersion)}, ${
      launcher ? `sandboxLauncher: { file: launcher, sha256: ${JSON.stringify(launcherSha)} }` : "sandboxLauncher: undefined"
    } };`,
  ].join("\n")
}

// The browser program of the build, the same way as the backend: its file and checksum, or null without it.
async function browserModuleContents(key: string | undefined) {
  if (!key) return "export default null"
  if (!backendVersion) throw new Error("crates/Cargo.toml has no version under [workspace.package]")
  const file = browserFile(key)
  const sha256 = createHash("sha256").update(await Bun.file(file).bytes()).digest("hex")
  return [
    `import file from ${JSON.stringify(file)} with { type: "file" };`,
    `export default { file, sha256: ${JSON.stringify(sha256)}, version: ${JSON.stringify(backendVersion)} };`,
  ].join("\n")
}

async function sandboxHelperModule(item: { os: string; arch: string }) {
  if (item.os !== "win32" || !existsSync(helperFile(item.arch))) return "export default null"
  const file = helperFile(item.arch)
  const sha256 = createHash("sha256").update(await Bun.file(file).bytes()).digest("hex")
  return [
    `import file from ${JSON.stringify(file)} with { type: "file" };`,
    `export default { file, sha256: ${JSON.stringify(sha256)} };`,
  ].join("\n")
}

// Checked before anything is built, so a failed release never leaves a half-written dist.
const agentdKeys = [...new Set(targets.map(agentdKey))]
// Every file the build embeds, named in full: a release build stops with the whole list before anything is built.
const missingAgentd = agentdKeys.flatMap((key) => {
  const files = [agentdFile(key), browserFile(key)]
  if (key.startsWith("windows")) files.push(launcherFile(key))
  return files.filter((file) => !existsSync(file))
})
// The command sandbox helper of the Windows builds (crates/windows-sandbox): beside the program in the archive, and
// inside the program for installations that have none beside it.
const helperFile = (arch: string) => path.join(dir, "sandbox-helper", arch, "yukioshi-sandbox-windows.exe")
const missingHelper = [...new Set(targets.filter((item) => item.os === "win32").map((item) => helperFile(item.arch)))].filter(
  (file) => !existsSync(file),
)
if (release && missingHelper.length > 0) throw new Error(`the Windows sandbox helper is missing:\n  ${missingHelper.join("\n  ")}`)
if (skipAgentdFlag && release) throw new Error("--skip-agentd is not allowed for a release build")
if (release && missingAgentd.length > 0) {
  throw new Error(`missing agent programs, build them first (crates/Cargo.toml, --release --locked):\n  ${missingAgentd.join("\n  ")}`)
}
const skipAgentd = skipAgentdFlag || missingAgentd.length > 0
if (!skipAgentdFlag && missingAgentd.length > 0) console.warn(`building without the agent programs: missing ${missingAgentd.join(", ")}`)

// Bun 1.4.4 skips native packages for the other libc by default, but the musl targets need them.
if (!skipInstall)
  await $`bun install --os="*" --cpu="*" --libc="*" @opentui/core@${pkg.dependencies["@opentui/core"]} @opencode/pty@${pkg.dependencies["@opencode/pty"]}`
const appArchive = path.join(dir, ".cache", "bun-app-archive.bin")
await Bun.write(appArchive, await buildAppArchive(Script.channel, Script.version, { skipBuild: skipWebUi }))
const appAssetsPlugin: BunPlugin = {
  name: "opencode-app-assets",
  setup(build) {
    build.onResolve({ filter: /^virtual:opencode-app-assets$/ }, () => ({
      path: "opencode-app-assets",
      namespace: "opencode",
    }))
    build.onLoad({ filter: /^opencode-app-assets$/, namespace: "opencode" }, () => ({
      loader: "js",
      // Embedded as a file, not a string: its bytes go into the executable once and unencoded.
      contents: `import { readFileSync } from "node:fs"
import archive from ${JSON.stringify(appArchive.replaceAll("\\", "/"))} with { type: "file" }
export default () => readFileSync(archive)`,
    }))
  },
}
const pluginRuntimeEntries = discoverPluginRuntimeSpecifiers()
const pluginRuntimeModulesSource = [
  "export const resolveHostPackageRoots = () => []",
  "const modules = {",
  ...[...pluginRuntimeEntries.keys()].map(
    (specifier) => `  ${JSON.stringify(specifier)}: ${pluginRuntimeLoaderCode(specifier, pluginRuntimeEntries)},`,
  ),
  "}",
  "export const loadRuntimeModules = () => modules",
].join("\n")
const pluginRuntimePlugin: BunPlugin = {
  name: "opencode-plugin-runtime",
  setup(build) {
    build.onLoad({ filter: /plugin[/\\]src[/\\]runtime-modules\.ts$/ }, () => ({
      contents: pluginRuntimeModulesSource,
      loader: "ts",
    }))
    build.onLoad({ filter: /[/\\]internal[/\\]httpApi(?:Scalar|Swagger)\.js$/ }, () => ({
      contents:
        'export const css = ""; export const javascript = \'document.body.textContent = "Scalar/Swagger UI assets are not bundled in YukiOshi"\'',
      loader: "js",
    }))
  },
}
// Bun drops `export * from "ws"` in this sideEffects-free module, leaving NodeWS.WebSocketServer undefined and
// failing every WebSocket upgrade in the compiled binary. Bun's built-in ws has no PerMessageDeflate.
const wsReexportPlugin: BunPlugin = {
  name: "ws-named-reexports",
  setup(build) {
    build.onLoad({ filter: /platform-node-shared[/\\]dist[/\\]NodeWS\.js$/ }, () => ({
      contents:
        'export { createWebSocketStream, extension, Receiver, Sender, subprotocol, WebSocket, WebSocketServer } from "ws"',
      loader: "js",
    }))
  },
}

// Code search's grammar files and LanceDB binding are not part of the program. They are packed into an extra file of
// the release, and the program holds the hash of that file and of everything in it (core/src/indexing/assets.ts).
const codeSearchDir = path.join(dir, "../code-search")
const { GRAMMAR_NAMES } = (await import(path.join(codeSearchDir, "src/files.ts"))) as { GRAMMAR_NAMES: string[] }
const grammarFiles = [
  ["tree-sitter.wasm", Bun.resolveSync("web-tree-sitter/tree-sitter.wasm", codeSearchDir)],
  ...GRAMMAR_NAMES.map((name) => [
    `tree-sitter-${name}.wasm`,
    Bun.resolveSync(`tree-sitter-wasms/out/tree-sitter-${name}.wasm`, codeSearchDir),
  ]),
]
const codeSearchPacks = new Map<string, Promise<unknown>>()
function lancedbPackage(item: (typeof allTargets)[number]) {
  // LanceDB has no build for Intel Macs; their file holds the grammars only, for the qdrant store.
  if (item.os === "darwin" && item.arch === "x64") return undefined
  const suffix = item.os === "linux" ? `-${item.abi === "musl" ? "musl" : "gnu"}` : item.os === "win32" ? "-msvc" : ""
  return `@lancedb/lancedb-${item.os}-${item.arch}${suffix}`
}
function codeSearchPack(item: (typeof allTargets)[number]) {
  const os = item.os === "win32" ? "windows" : item.os
  const name = `${binary}-code-search-${os}-${item.arch}${item.abi ? `-${item.abi}` : ""}.pack.gz`
  const existing = codeSearchPacks.get(name)
  if (existing) return existing
  const pack = (async () => {
    const native = lancedbPackage(item)
    const lancedbDir = path.dirname(Bun.resolveSync("@lancedb/lancedb/package.json", codeSearchDir))
    const sources = [
      ...grammarFiles,
      ...(native ? [["lancedb.node", Bun.resolveSync(native, lancedbDir)]] : []),
      // The licences of what is in the file.
      ["THIRD-PARTY-NOTICES.md", path.join(dir, "../../THIRD-PARTY-NOTICES.md")],
    ]
    const contents = await Promise.all(
      sources.map(async ([file, source]) => ({ name: file, bytes: await Bun.file(source).bytes() })),
    )
    const packed = Bun.gzipSync(Buffer.concat(contents.map((file) => file.bytes)), { level: 9 })
    await Bun.write(path.join(outdir, name), packed)
    const hash = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")
    return {
      version: Script.version,
      name,
      sha256: hash(packed),
      size: packed.byteLength,
      files: contents.map((file) => ({ name: file.name, sha256: hash(file.bytes), size: file.bytes.byteLength })),
    }
  })()
  codeSearchPacks.set(name, pack)
  return pack
}

for (const item of targets) {
  const opencodePty = await resolveOpencodePty({
    platform: item.os,
    arch: item.arch,
    ...(item.os === "linux" ? { libc: item.abi ?? "glibc" } : {}),
  })
  const opencodePtyPlugin: BunPlugin = {
    name: "opencode-pty-binary",
    setup(build) {
      build.onLoad({ filter: /persistent-pty[/\\]pty-binding\.ts$/ }, () => ({
        loader: "js",
        contents: opencodePty
          ? `import file from ${JSON.stringify(opencodePty.source)} with { type: "file" }
export default { path: file, version: ${JSON.stringify(opencodePty.version)}, sha256: ${JSON.stringify(opencodePty.sha256)} }`
          : "export default undefined",
      }))
    },
  }
  const ripgrep = skipRipgrep ? undefined : await resolveRipgrep(item)
  const ripgrepPlugin: BunPlugin = {
    name: "ripgrep-binary",
    setup(build) {
      build.onLoad({ filter: /ripgrep[/\\]bundled\.ts$/ }, () => ({
        loader: "js",
        contents: ripgrep
          ? `import file from ${JSON.stringify(ripgrep.path.replaceAll("\\", "/"))} with { type: "file" }
export default { path: file, sha256: ${JSON.stringify(ripgrep.sha256)} }`
          : "export default undefined",
      }))
    },
  }
  const simulationInputs = new Set<string>()
  const simulationGraphPlugin: BunPlugin = {
    name: "opencode-simulation-graph",
    setup(build) {
      build.onLoad(
        { filter: /packages[/\\]simulation[/\\]src[/\\](frontend[/\\](simulation|server)|control-server)\.ts$/ },
        (args) => void simulationInputs.add(args.path),
      )
    },
  }
  const parcelWatcherPackage = `@parcel/watcher-${item.os}-${item.arch}${item.os === "linux" ? `-${item.abi ?? "glibc"}` : ""}`
  const parcelWatcherPlugin: BunPlugin = {
    name: "parcel-watcher-binding",
    setup(build) {
      build.onLoad({ filter: /filesystem[/\\]watcher-binding\.ts$/ }, () => ({
        contents: `export default () => require(${JSON.stringify(parcelWatcherPackage)})`,
        loader: "js",
      }))
    },
  }
  // The machine link's Iroh binding: this target's native package is embedded, and a target with none (Intel Macs)
  // gets `undefined`, which the server takes as Iroh being unavailable.
  const irohPackage =
    item.os === "darwin" && item.arch === "x64"
      ? undefined
      : `@number0/iroh-${item.os}-${item.arch}${item.os === "linux" ? `-${item.abi === "musl" ? "musl" : "gnu"}` : item.os === "win32" ? "-msvc" : ""}`
  const irohBindingPlugin: BunPlugin = {
    name: "iroh-binding",
    setup(build) {
      build.onLoad({ filter: /machine[/\\]iroh-binding\.ts$/ }, () => ({
        contents: `export default async () => ${irohPackage ? `require(${JSON.stringify(irohPackage)})` : "undefined"}`,
        loader: "js",
      }))
    },
  }
  const codeSearch = await codeSearchPack(item)
  const codeSearchPlugin: BunPlugin = {
    name: "code-search-asset",
    setup(build) {
      build.onLoad({ filter: /indexing[/\\]assets-bundled\.ts$/ }, () => ({
        contents: `export default ${JSON.stringify(codeSearch)}`,
        loader: "js",
      }))
    },
  }
  const lancedbBindingPlugin: BunPlugin = {
    name: "lancedb-binding",
    setup(build) {
      build.onLoad({ filter: /lancedb[/\\]dist[/\\]native\.js$/ }, () => ({
        // Set from the downloaded file before the store is first loaded.
        contents: `if (!globalThis.yukioshiLanceDBBinding) throw new Error("The LanceDB store is not installed")
module.exports = require(globalThis.yukioshiLanceDBBinding)`,
        loader: "js",
      }))
    },
  }
  const agentdContents = await agentdModule(skipAgentd ? undefined : agentdKey(item))
  const browserContents = await browserModuleContents(skipAgentd ? undefined : agentdKey(item))
  const helperContents = await sandboxHelperModule(item)
  const agentdPlugin: BunPlugin = {
    name: "agent-backend-binary",
    setup(build) {
      build.onLoad({ filter: /agent-backend[/\\]bundled\.ts$/ }, () => ({ loader: "js", contents: agentdContents }))
      build.onLoad({ filter: /agent-backend[/\\]bundled-browser\.ts$/ }, () => ({ loader: "js", contents: browserContents }))
      build.onLoad({ filter: /agent-backend[/\\]bundled-sandbox-helper\.ts$/ }, () => ({ loader: "js", contents: helperContents }))
    },
  }
  const target = targetName(item)
  const name = target.replace(binary, "cli")
  const executablePath = await compileExecutable(item)
  console.log(`building ${name}`)
  const result = await Bun.build({
    entrypoints: ["./src/index.ts", "./src/photon-worker.ts", "./src/claude-folder-worker.ts"],
    tsconfig: "./tsconfig.json",
    plugins: [
      appAssetsPlugin,
      solidPlugin,
      parcelWatcherPlugin,
      irohBindingPlugin,
      lancedbBindingPlugin,
      agentdPlugin,
      codeSearchPlugin,
      opencodePtyPlugin,
      ripgrepPlugin,
      pluginRuntimePlugin,
      wsReexportPlugin,
      simulationGraphPlugin,
      modelsSnapshot,
    ],
    external: ["node-gyp"],
    format: "esm",
    metafile: true,
    minify: true,
    bytecode: true,
    sourcemap: Script.channel === "dev" || Script.channel === "local" ? "inline" : "none",
    splitting: true,
    compile: {
      autoloadBunfig: false,
      autoloadDotenv: false,
      autoloadTsconfig: true,
      autoloadPackageJson: true,
      target: target.replace(binary, "bun") as Bun.Build.CompileTarget,
      ...(executablePath ? { executablePath } : {}),
      outfile: path.join(outdir, name, "bin", binary),
      execArgv: [
        "--smol",
        `--user-agent=yukioshi/${Script.channel}/${Script.version}/cli`,
        "--use-system-ca",
        "--no-warnings",
        "--",
      ],
      windows: {},
    },
    define: {
      YUKIOSHI_VERSION: `'${Script.version}'`,
      YUKIOSHI_CLI_NAME: "'yukioshi'",
      YUKIOSHI_CHANNEL: `'${Script.channel}'`,
      YUKIOSHI_ARTIFACT: `'cli'`,
      ...(highlights ? { YUKIOSHI_RELEASE_HIGHLIGHTS: JSON.stringify(highlights) } : {}),
      YUKIOSHI_LIBC: item.os === "linux" ? `'${item.abi ?? "glibc"}'` : "undefined",
      // FFF_LIBC selects the fff native lib variant: "musl" or "gnu".
      FFF_LIBC: item.os === "linux" ? `'${item.abi ?? "gnu"}'` : "undefined",
      ...(item.os === "linux" ? { "process.env.OPENTUI_LIBC": JSON.stringify(item.abi ?? "glibc") } : {}),
    },
  })

  if (!result.success) {
    for (const log of result.logs) console.error(log)
    process.exit(1)
  }
  verifySimulationGraph(simulationInputs)
  if (!result.metafile) throw new Error("the build gave no module list")
  verifyNoVendorCode(result.metafile.inputs)
  const executableName = item.os === "win32" ? `${binary}.exe` : binary
  const binDir = path.join(outdir, name, "bin")
  // Bun writes external chunk *.map files alongside the compiled binary when splitting + sourcemap are enabled on dev.
  for (const file of new Bun.Glob("*.map").scanSync({ cwd: binDir })) {
    await rm(path.join(binDir, file), { force: true })
  }
  await NativeArch.verify(path.join(binDir, executableName), item.arch)

  // Windows builds take the sandbox helper along, which the release builds on Windows beforehand. A local build
  // may do without: commands then ask for permission, as they do without a sandbox.
  const helperFiles: string[] = []
  if (item.os === "win32") {
    const helper = helperFile(item.arch)
    if (!(await Bun.file(helper).exists())) {
      if (release) throw new Error(`the Windows sandbox helper is missing: ${helper}`)
      console.log(`no Windows sandbox helper at ${helper}; building without it`)
    } else {
      const crate = path.join(dir, "../../crates/windows-sandbox")
      for (const [source, kind] of [
        [helper, "exe"],
        [path.join(crate, "LICENSE"), "LICENSE"],
        [path.join(crate, "NOTICE"), "NOTICE"],
      ] as const) {
        await Bun.write(path.join(binDir, `yukioshi-sandbox-windows.${kind}`), Bun.file(source))
        helperFiles.push(`bin/yukioshi-sandbox-windows.${kind}`)
      }
    }
  }

  await Bun.write(
    path.join(outdir, name, "package.json"),
    JSON.stringify(
      {
        name: `@yukioshi/${name}`,
        version: Script.version,
        license: "MIT",
        repository: { type: "git", url: "git+https://github.com/ahmed-alxawad/YukiOshiCode.git" },
        os: [item.os],
        cpu: [item.arch],
        files: [`bin/${executableName}`, ...helperFiles],
      },
      null,
      2,
    ),
  )
  await verifyArtifact(path.join(outdir, name))

  // The updater of a released version refuses a binary that prints anything but the bare version.
  if (item.os === process.platform && item.arch === process.arch && item.abi === undefined) {
    const reported = (await $`${path.join(binDir, executableName)} --version`.text()).trim()
    if (reported !== Script.version) throw new Error(`${target} --version printed "${reported}", not ${Script.version}`)
  }
  if (release) await archiveRelease({ binDir, outdir, target, os: item.os })
}

async function compileExecutable(item: (typeof allTargets)[number]) {
  const release = process.env.BUN_COMPILE_RELEASE
  if (!release) return

  const platform = item.os === "win32" ? "windows" : item.os
  const name = [
    "bun",
    platform,
    item.arch === "arm64" ? "aarch64" : item.arch,
    item.abi,
    item.avx2 === false ? "baseline" : undefined,
  ]
    .filter(Boolean)
    .join("-")
  const cache = path.join(outdir, ".bun", release)
  const executable = path.join(cache, name, item.os === "win32" ? "bun.exe" : "bun")
  if (await Bun.file(executable).exists()) return executable

  await mkdir(cache, { recursive: true })
  const archive = path.join(cache, `${name}.zip`)
  const assets = await compileReleaseAssets(release)
  const url = assets.get(`${name}.zip`)
  if (!url) throw new Error(`Bun release ${release} does not include ${name}.zip`)
  const sumsUrl = assets.get("SHASUMS256.txt")
  if (!sumsUrl) throw new Error(`Bun release ${release} does not include SHASUMS256.txt`)
  const token = process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN
  const headers = { Accept: "application/octet-stream", ...(token ? { Authorization: `Bearer ${token}` } : {}) }
  const [response, sums] = await Promise.all([fetch(url, { headers }), fetch(sumsUrl, { headers })])
  if (!response.ok) throw new Error(`Failed to download ${name} from Bun release ${release}: ${response.status}`)
  if (!sums.ok) throw new Error(`Failed to download Bun release ${release} checksums: ${sums.status}`)
  const expected = (await sums.text())
    .split("\n")
    .find((line) => line.trimEnd().endsWith(`  ${name}.zip`))
    ?.split(/\s+/)[0]
  if (!expected) throw new Error(`Missing checksum for ${name}.zip in Bun release ${release}`)
  // Stream to disk instead of `Bun.write(archive, response)`: passing the Response object
  // hangs forever if it gets GC'd mid-download (https://github.com/oven-sh/bun/issues/40278).
  const hash = createHash("sha256")
  const sink = Bun.file(archive).writer()
  for await (const chunk of response.body!) {
    hash.update(chunk)
    await sink.write(chunk)
  }
  await sink.end()
  if (hash.digest("hex") !== expected) {
    await rm(archive)
    throw new Error(`Checksum mismatch for ${name}.zip in Bun release ${release}`)
  }
  await $`unzip -oq ${archive} -d ${cache}`
  await rm(archive)
  return executable
}

function compileReleaseAssets(release: string) {
  const existing = releaseAssets.get(release)
  if (existing) return existing
  const token = process.env.GH_TOKEN ?? process.env.GITHUB_TOKEN
  // Beta builds each CLI in its own job; authenticated requests avoid the per-IP limit on shared runners.
  const pending = fetch(`https://api.github.com/repos/oven-sh/bun/releases/tags/${release}?cache=${Date.now()}`, {
    headers: token ? { Authorization: `Bearer ${token}` } : {},
  })
    .then(async (response) => {
      if (!response.ok) throw new Error(`Failed to resolve Bun release ${release}: ${response.status}`)
      const data: unknown = await response.json()
      if (typeof data !== "object" || data === null || !("assets" in data) || !Array.isArray(data.assets)) {
        throw new Error(`Bun release ${release} returned invalid metadata`)
      }
      return new Map(
        data.assets
          .filter(
            (asset): asset is { name: string; url: string } =>
              typeof asset === "object" &&
              asset !== null &&
              "name" in asset &&
              typeof asset.name === "string" &&
              "url" in asset &&
              typeof asset.url === "string",
          )
          .map((asset) => [asset.name, asset.url]),
      )
    })
    .catch((error) => {
      releaseAssets.delete(release)
      throw error
    })
  releaseAssets.set(release, pending)
  return pending
}

function targetName(item: (typeof allTargets)[number]) {
  return [
    binary,
    item.os === "win32" ? "windows" : item.os,
    item.arch,
    item.avx2 === false ? "baseline" : undefined,
    item.abi,
  ]
    .filter(Boolean)
    .join("-")
}
