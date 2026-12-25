#!/usr/bin/env bun

import { $ } from "bun"
import path from "path"
import fs from "fs"
import { fileURLToPath } from "url"
import { createSolidTransformPlugin } from "@opentui/solid/bun-plugin"

const __filename = fileURLToPath(import.meta.url)
const __dirname = path.dirname(__filename)
const dir = path.resolve(__dirname, "..")

process.chdir(dir)

const generated = await import("./generate.ts")

import { Script } from "@yukioshi/script"
import pkg from "../package.json"

const singleFlag = process.argv.includes("--single")
const baselineFlag = process.argv.includes("--baseline")
const skipInstall = process.argv.includes("--skip-install")
const sourcemapsFlag = process.argv.includes("--sourcemaps")
const plugin = createSolidTransformPlugin()
// YukiOshi Code is terminal-only: there is no web UI to embed unless a packages/app checkout exists.
const skipEmbedWebUi =
  process.argv.includes("--skip-embed-web-ui") || !fs.existsSync(path.join(import.meta.dirname, "../../app"))
// Local builds may leave out the agent backend; release builds may not (see the check below).
const skipAgentd = process.argv.includes("--skip-agentd")

const createEmbeddedWebUIBundle = async () => {
  console.log(`Building Web UI to embed in the binary`)
  const appDir = path.join(import.meta.dirname, "../../app")
  const dist = path.join(appDir, "dist")
  await $`YUKIOSHI_CHANNEL=${Script.channel} bun run --cwd ${appDir} build`
  const files = (await Array.fromAsync(new Bun.Glob("**/*").scan({ cwd: dist })))
    .map((file) => file.replaceAll("\\", "/"))
    .filter((file) => !file.endsWith(".map"))
    .sort()
  const imports = files.map((file, i) => {
    const spec = path.relative(dir, path.join(dist, file)).replaceAll("\\", "/")
    return `import file_${i} from ${JSON.stringify(spec.startsWith(".") ? spec : `./${spec}`)} with { type: "file" };`
  })
  const entries = files.map((file, i) => `  ${JSON.stringify(file)}: file_${i},`)
  return [
    `// Import all files as file_$i with type: "file"`,
    ...imports,
    `// Export with original mappings`,
    `export default {`,
    ...entries,
    `}`,
  ].join("\n")
}

// Built-in skills ship inside the binary; src/skill/index.ts extracts them to the cache on first use.
const createEmbeddedSkillsBundle = async () => {
  const skillsDir = path.join(dir, "skills")
  const files = (await Array.fromAsync(new Bun.Glob("**/*").scan({ cwd: skillsDir })))
    .map((file) => file.replaceAll("\\", "/"))
    .sort()
  const imports = files.map(
    (file, i) => `import file_${i} from ${JSON.stringify(`./skills/${file}`)} with { type: "file" };`,
  )
  const entries = files.map((file, i) => `  ${JSON.stringify(file)}: file_${i},`)
  return [...imports, `export default {`, ...entries, `}`].join("\n")
}

// The agent backend (crates/agentd) is built separately and placed in packages/opencode/agentd, one
// static file per OS and architecture. Every Linux target embeds the static musl build.
const agentdDir = path.join(dir, "agentd")
const agentdKey = (item: { os: string; arch: string }) => `${item.os === "win32" ? "windows" : item.os}-${item.arch}`
const agentdFile = (key: string) =>
  path.join(agentdDir, `yukioshi-agentd-${key}${key.startsWith("windows") ? ".exe" : ""}`)
const backendVersion = fs
  .readFileSync(path.join(dir, "../../crates/Cargo.toml"), "utf8")
  .match(/\[workspace\.package\][^[]*?^version = "([^"]+)"/m)?.[1]
if (!backendVersion) throw new Error("crates/Cargo.toml has no version under [workspace.package]")

// The TypeScript side imports this module (src/agent-backend/embedded.ts). It is `null` when the
// build leaves the backend out, so the program can say so instead of failing on a missing module.
const createEmbeddedAgentdModule = async (key: string | undefined) => {
  if (!key) return "export default null"
  const file = agentdFile(key)
  const sha256 = new Bun.CryptoHasher("sha256").update(await Bun.file(file).arrayBuffer()).digest("hex")
  return [
    `import file from ${JSON.stringify(file)} with { type: "file" };`,
    `export default { file, sha256: ${JSON.stringify(sha256)}, version: ${JSON.stringify(backendVersion)} };`,
  ].join("\n")
}

const embeddedFileMap = skipEmbedWebUi ? null : await createEmbeddedWebUIBundle()
const embeddedSkills = await createEmbeddedSkillsBundle()
const treeSitterWorker = await Bun.file(fileURLToPath(import.meta.resolve("@opentui/core/parser.worker"))).text()

const allTargets: {
  os: string
  arch: "arm64" | "x64"
  abi?: "musl"
  avx2?: false
}[] = [
  {
    os: "linux",
    arch: "arm64",
  },
  {
    os: "linux",
    arch: "x64",
  },
  {
    os: "linux",
    arch: "x64",
    avx2: false,
  },
  {
    os: "linux",
    arch: "arm64",
    abi: "musl",
  },
  {
    os: "linux",
    arch: "x64",
    abi: "musl",
  },
  {
    os: "linux",
    arch: "x64",
    abi: "musl",
    avx2: false,
  },
  {
    os: "darwin",
    arch: "arm64",
  },
  {
    os: "darwin",
    arch: "x64",
  },
  {
    os: "darwin",
    arch: "x64",
    avx2: false,
  },
  {
    os: "win32",
    arch: "arm64",
  },
  {
    os: "win32",
    arch: "x64",
  },
  {
    os: "win32",
    arch: "x64",
    avx2: false,
  },
]

const targets = singleFlag
  ? allTargets.filter((item) => {
      if (item.os !== process.platform || item.arch !== process.arch) {
        return false
      }

      // When building for the current platform, prefer a single native binary by default.
      // Baseline binaries require additional Bun artifacts and can be flaky to download.
      if (item.avx2 === false) {
        return baselineFlag
      }

      // also skip abi-specific builds for the same reason
      if (item.abi !== undefined) {
        return false
      }

      return true
    })
  : allTargets

// Checked before anything is deleted, so a failed release never leaves dist half-written.
const agentdKeys = [...new Set(targets.map(agentdKey))]
const missingAgentd = agentdKeys.filter((key) => !fs.existsSync(agentdFile(key)))
if (skipAgentd && Script.release) throw new Error("--skip-agentd is not allowed for a release build")
if (!skipAgentd && missingAgentd.length > 0) {
  throw new Error(
    `missing agent backend for ${missingAgentd.join(", ")} in ${agentdDir}: build crates/agentd first, ` +
      "or pass --skip-agentd for a local build without it",
  )
}

await $`rm -rf dist`

const binaries: Record<string, string> = {}
if (!skipInstall) {
  await $`bun install --os="*" --cpu="*" @opentui/core@${pkg.dependencies["@opentui/core"]}`
  await $`bun install --os="*" --cpu="*" @parcel/watcher@${pkg.dependencies["@parcel/watcher"]}`
  await $`bun install --os="*" --cpu="*" @ff-labs/fff-bun@${pkg.dependencies["@ff-labs/fff-bun"]}`
}
for (const item of targets) {
  const name = [
    pkg.name,
    // changing to win32 flags npm for some reason
    item.os === "win32" ? "windows" : item.os,
    item.arch,
    item.avx2 === false ? "baseline" : undefined,
    item.abi === undefined ? undefined : item.abi,
  ]
    .filter(Boolean)
    .join("-")
  console.log(`building ${name}`)
  await $`mkdir -p dist/${name}/bin`
  const embeddedAgentd = await createEmbeddedAgentdModule(skipAgentd ? undefined : agentdKey(item))

  const workerPath = "./src/cli/tui/worker.ts"
  const treeSitterWorkerPath = "opentui-tree-sitter-worker.js"
  const bunfsRoot = item.os === "win32" ? "B:/~BUN/root/" : "/$bunfs/root/"

  await Bun.build({
    conditions: ["bun", "node"],
    tsconfig: "./tsconfig.json",
    plugins: [plugin],
    external: ["node-gyp"],
    format: "esm",
    minify: true,
    sourcemap: sourcemapsFlag ? "linked" : "none",
    splitting: false,
    // No precompiled bytecode: with the pinned Bun (1.3.14) a bytecode build crashed on Windows at
    // launch and lost the embedded built-in skills on linux-x64, which the v0.3.3 release checks caught.
    compile: {
      autoloadBunfig: false,
      autoloadDotenv: false,
      autoloadTsconfig: true,
      autoloadPackageJson: true,
      target: name.replace(pkg.name, "bun") as any,
      outfile: `dist/${name}/bin/yukioshi`,
      execArgv: [`--user-agent=yukioshi/${Script.version}`, "--use-system-ca", "--"],
      windows: {},
    },
    files: {
      [treeSitterWorkerPath]: treeSitterWorker,
      "yukioshi-skills.gen.ts": embeddedSkills,
      "yukioshi-agentd.gen.ts": embeddedAgentd,
      ...(embeddedFileMap ? { "opencode-web-ui.gen.ts": embeddedFileMap } : {}),
    },
    entrypoints: [
      "./src/index.ts",
      workerPath,
      treeSitterWorkerPath,
      "yukioshi-skills.gen.ts",
      "yukioshi-agentd.gen.ts",
      ...(embeddedFileMap ? ["opencode-web-ui.gen.ts"] : []),
    ],
    define: {
      FFF_LIBC: JSON.stringify(item.abi === "musl" ? "musl" : "gnu"),
      YUKIOSHI_VERSION: `'${Script.version}'`,
      YUKIOSHI_MODELS_DEV: generated.modelsData,
      OTUI_TREE_SITTER_WORKER_PATH: bunfsRoot + treeSitterWorkerPath,
      YUKIOSHI_WORKER_PATH: workerPath,
      YUKIOSHI_CHANNEL: `'${Script.channel}'`,
      YUKIOSHI_LIBC: item.os === "linux" ? `'${item.abi ?? "glibc"}'` : "",
      ...(item.os === "linux" ? { "process.env.OPENTUI_LIBC": JSON.stringify(item.abi ?? "glibc") } : {}),
    },
  })

  // Embedding the bundle invalidates the linker's ad-hoc signature, and macOS 27+
  // SIGKILLs binaries with invalid pages. Re-sign ad-hoc; release CI re-signs with Developer ID.
  if (item.os === "darwin" && process.platform === "darwin") {
    await $`codesign --force --sign - dist/${name}/bin/yukioshi`
  }

  // Smoke test: only run if binary is for current platform
  if (
    !process.argv.includes("--skip-smoke") &&
    item.os === process.platform &&
    item.arch === process.arch &&
    !item.abi
  ) {
    const binaryPath = `dist/${name}/bin/yukioshi`
    console.log(`Running smoke test: ${binaryPath} --version`)
    try {
      const versionOutput = await $`${binaryPath} --version`.text()
      console.log(`Smoke test passed: ${versionOutput.trim()}`)
    } catch (e) {
      console.error(`Smoke test failed for ${name}:`, e)
      process.exit(1)
    }
    if (!skipAgentd) {
      // Starts the embedded backend from this program and checks its version.
      await $`${binaryPath} debug agentd`
    }
  }

  await $`rm -rf ./dist/${name}/bin/tui`
  await Bun.file(`dist/${name}/package.json`).write(
    JSON.stringify(
      {
        name,
        version: Script.version,
        preferUnplugged: true,
        os: [item.os],
        cpu: [item.arch],
        ...(item.abi ? { libc: [item.abi] } : {}),
      },
      null,
      2,
    ),
  )
  binaries[name] = Script.version
}

// Every build stages the licence files next to the binary; the release archives are made from that folder.
const rootDir = path.resolve(dir, "../..")
for (const key of Object.keys(binaries)) {
  fs.copyFileSync(path.join(rootDir, "LICENSE"), `dist/${key}/bin/LICENSE`)
  fs.copyFileSync(path.join(rootDir, "THIRD-PARTY-NOTICES.md"), `dist/${key}/bin/THIRD-PARTY-NOTICES.md`)
}

if (Script.release) {
  for (const key of Object.keys(binaries)) {
    if (key.includes("linux")) {
      await $`tar -czf ../../${key}.tar.gz *`.cwd(`dist/${key}/bin`)
    } else {
      await $`zip -r ../../${key}.zip *`.cwd(`dist/${key}/bin`)
    }
  }
}

if (Script.release) {
  await $`gh release upload v${Script.version} ./dist/*.zip ./dist/*.tar.gz --clobber --repo ${process.env.GH_REPO}`
}

export { binaries }
