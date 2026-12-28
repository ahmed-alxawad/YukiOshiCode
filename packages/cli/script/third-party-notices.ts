#!/usr/bin/env bun
// Generates THIRD-PARTY-NOTICES.md at the repo root.
// Usage: bun run notices   (from the repo root). NOTICES_CARGO overrides the cargo program.
//
// It covers the npm packages in the compiled binary, the Rust crates of the agent backend, the agent browser and the
// Windows sandbox launcher for every release target, the libraries linked into those programs, and code copied from
// other projects into crates/. The npm package set is the one that ends up in the compiled binary: the entry points
// are bundled with Bun's bundler (same options as script/build.ts, without compile) and every node_modules package
// that appears in the metafile inputs is listed. Workspace packages are skipped. Nothing is written when a licence is
// unknown or not on the allow list.
import fs from "node:fs"
import path from "node:path"
import { createSolidTransformPlugin } from "@opentui/solid/bun-plugin"
import { ALLOWED_LICENSES, isAllowedLicense } from "./third-party-licenses"

const pkgDir = path.resolve(import.meta.dirname, "..")
const repoRoot = path.resolve(pkgDir, "../..")
const cratesDir = path.join(repoRoot, "crates")
const licensesDir = path.join(repoRoot, "licenses")
const outFile = path.join(repoRoot, "THIRD-PARTY-NOTICES.md")
const LICENSE_NAME = /^(licen[cs]e|copying|unlicense|notice)([-_.].*)?$/i

// Licences that are not software licences in the usual sense, checked by hand. Each is named in the
// output with its reason, so the exception is visible to anyone reading the notices.
const REVIEWED: Record<string, { license: string; reason: string }> = {
  "caniuse-lite@1.0.30001809": { license: "CC-BY-4.0", reason: "browser data table, not code" },
  "spdx-exceptions@2.5.0": { license: "CC-BY-3.0", reason: "SPDX list data, not code" },
  // The registry metadata of this version names no licence. The MIT licence is in the source
  // repository (LICENSE, and "license" in packages/poe-oauth/package.json there) and in the registry.
  "poe-oauth@0.0.8": {
    license: "MIT",
    reason: "registry metadata names no licence; source github.com/poe-platform/poe-code is MIT",
  },
}

// The Rust targets the programs are released for. The union of their dependencies is what ships.
const RUST_TARGETS = [
  "x86_64-unknown-linux-musl",
  "aarch64-unknown-linux-musl",
  "x86_64-apple-darwin",
  "aarch64-apple-darwin",
  "x86_64-pc-windows-msvc",
  "aarch64-pc-windows-msvc",
]

// The Rust programs that ship, by the workspace that builds them.
const RUST_PROGRAMS: { folder: string; roots: string[]; targets: string[] }[] = [
  { folder: cratesDir, roots: ["yukioshi-agentd", "yukioshi-agent-browser"], targets: RUST_TARGETS },
  // A workspace of its own, with its own lock file.
  {
    folder: path.join(cratesDir, "windows-sandbox"),
    roots: ["yukioshi-sandbox-windows"],
    targets: RUST_TARGETS.filter((target) => target.includes("windows")),
  },
]

// Code copied from other projects. A file of crates/ counts as copied when its first lines say so,
// as the project's rules require ("Adapted from <project>, ..."). A project with no such file is left out.
const COPIED: { project: string; from: string; repository: string; license: string; texts: string[] }[] = [
  {
    project: "herdr-core",
    from: "herdr",
    repository: "https://github.com/herdrdev/herdr-core",
    license: "Apache-2.0",
    texts: ["Apache-2.0.txt"],
  },
  {
    project: "OpenAI Codex",
    from: "Codex",
    repository: "https://github.com/openai/codex",
    license: "Apache-2.0",
    texts: ["Apache-2.0.txt", "codex-NOTICE.txt"],
  },
  {
    project: "Hermes agent",
    from: "Hermes agent",
    repository: "https://github.com/NousResearch/hermes-agent",
    license: "MIT",
    texts: ["hermes-agent-MIT.txt"],
  },
]

// Libraries that are linked into the Linux and Windows backend but are not in any package metadata.
const LINKED: { name: string; license: string; repository: string; texts: string[] }[] = [
  {
    name: "Rust standard library (linked into the Rust programs)",
    license: "MIT OR Apache-2.0",
    repository: "https://github.com/rust-lang/rust",
    texts: ["rust-LICENSE-MIT.txt", "Apache-2.0.txt"],
  },
  {
    name: "musl libc (linked statically into the Linux yukioshi-agentd)",
    license: "MIT",
    repository: "https://musl.libc.org",
    texts: ["musl-COPYRIGHT.txt"],
  },
]

type Notice = {
  heading: string
  license: string
  repository: string
  details: string[]
  texts: { file: string; text: string }[]
  missingText?: boolean
}

const readLicenseFiles = (dir: string) => {
  if (!fs.existsSync(dir)) return []
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .filter((d) => d.isFile() && LICENSE_NAME.test(d.name))
    .map((d) => d.name)
    .sort()
    .map((file) => ({ file, text: fs.readFileSync(path.join(dir, file), "utf8").replace(/\r\n/g, "\n").trim() }))
}

const readLicensesFolder = (names: string[]) =>
  names.map((file) => {
    const full = path.join(licensesDir, file)
    if (!fs.existsSync(full)) throw new Error(`missing licence text ${full}`)
    return { file: `licenses/${file}`, text: fs.readFileSync(full, "utf8").replace(/\r\n/g, "\n").trim() }
  })

// ---------- npm packages (the ones bundled into the compiled binary)

// A reviewed exception stands in for a licence that the package metadata does not name, and only for
// the exact version it was reviewed for.
const licenseFor = (heading: string, declared: string) => {
  const reviewed = REVIEWED[heading]
  return reviewed && declared === "UNKNOWN" ? reviewed.license : declared
}

const npmNotices = async (): Promise<Notice[]> => {
  process.chdir(pkgDir)
  const result = await Bun.build({
    tsconfig: "./tsconfig.json",
    plugins: [createSolidTransformPlugin()],
    // Native platform packages are optional and not installed for every platform.
    external: ["node-gyp", "@lancedb/lancedb-*", "@opentui/core-*", "@parcel/watcher-*", "@number0/iroh-*", "virtual:*"],
    format: "esm",
    splitting: true,
    target: "bun",
    metafile: true,
    entrypoints: ["./src/index.ts", "./src/photon-worker.ts", "./src/claude-folder-worker.ts"],
  })
  if (!result.success || !result.metafile) {
    for (const log of result.logs) console.error(String(log))
    throw new Error("bundling failed")
  }

  const roots = new Set<string>()
  for (const input of Object.keys(result.metafile.inputs)) {
    const abs = path.resolve(pkgDir, input)
    const marker = `${path.sep}node_modules${path.sep}`
    const at = abs.lastIndexOf(marker)
    if (at < 0) continue
    const parts = abs.slice(at + marker.length).split(path.sep)
    const n = parts[0]!.startsWith("@") ? 2 : 1
    roots.add(abs.slice(0, at + marker.length) + parts.slice(0, n).join(path.sep))
  }

  // Not in the bundle: the grammar files of code search's extra download.
  roots.add(path.dirname(Bun.resolveSync("tree-sitter-wasms/package.json", path.join(repoRoot, "packages/code-search"))))

  const notices: Notice[] = []
  for (const root of [...roots].sort()) {
    const json = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"))
    const name: string = json.name
    if (name === "yukioshi" || name.startsWith("@yukioshi/")) continue
    const lic = json.license ?? json.licenses
    const license = !lic
      ? "UNKNOWN"
      : typeof lic === "string"
        ? lic
        : Array.isArray(lic)
          ? lic.map((l: any) => l.type ?? String(l)).join(" OR ")
          : (lic.type ?? "UNKNOWN")
    const heading = `${name}@${json.version}`
    const repo = typeof json.repository === "string" ? json.repository : (json.repository?.url ?? "")
    const texts = readLicenseFiles(root)
    notices.push({
      heading,
      license: licenseFor(heading, license),
      repository: repo.replace(/^git\+/, "").replace(/\.git$/, "") || "not specified",
      details: [],
      texts,
      missingText: texts.length === 0,
    })
  }
  return notices
}

// ---------- Rust crates of the agent backend

type CargoPackage = {
  id: string
  name: string
  version: string
  license: string | null
  manifest_path: string
  source: string | null
  repository: string | null
}
type CargoMetadata = {
  packages: CargoPackage[]
  resolve: { nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[] }
}

const cargoMetadata = async (folder: string, target: string): Promise<CargoMetadata> => {
  const cargo = process.env.NOTICES_CARGO ?? "cargo"
  const child = Bun.spawn([cargo, "metadata", "--locked", "--format-version", "1", "--filter-platform", target], {
    cwd: folder,
    stdout: "pipe",
    stderr: "pipe",
  })
  const [out, err, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  if (code !== 0) throw new Error(`cargo metadata failed for ${target}: ${err.trim()}`)
  return JSON.parse(out) as CargoMetadata
}

// Registry and git packages reached through normal (not dev or build) dependencies of the programs.
const shippedRustPackages = (meta: CargoMetadata, roots: string[]) => {
  const packages = new Map(meta.packages.map((p) => [p.id, p]))
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]))
  const seen = new Set<string>()
  const pending = roots.map((name) => {
    const root = meta.packages.find((p) => p.name === name)
    if (!root) throw new Error(`cargo metadata has no package ${name}`)
    return root.id
  })
  while (pending.length > 0) {
    const id = pending.pop()!
    if (seen.has(id)) continue
    seen.add(id)
    for (const dep of nodes.get(id)?.deps ?? []) {
      if (dep.dep_kinds.some((kind) => kind.kind === null)) pending.push(dep.pkg)
    }
  }
  return [...seen].map((id) => packages.get(id)!).filter((p) => p.source !== null)
}

const rustNotices = async (): Promise<Notice[]> => {
  const byVersion = new Map<string, CargoPackage>()
  for (const program of RUST_PROGRAMS) {
    for (const target of program.targets) {
      for (const pkg of shippedRustPackages(await cargoMetadata(program.folder, target), program.roots)) {
        byVersion.set(`${pkg.name}@${pkg.version}`, pkg)
      }
    }
  }
  return [...byVersion.values()]
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version))
    .map((pkg) => {
      const texts = readLicenseFiles(path.dirname(pkg.manifest_path))
      return {
        heading: `${pkg.name}@${pkg.version}`,
        license: pkg.license ?? "UNKNOWN",
        repository: pkg.repository ?? "not specified",
        details: [],
        texts,
        missingText: texts.length === 0,
      }
    })
}

// ---------- code copied from other projects

const copiedNotices = (): Notice[] => {
  const files = new Bun.Glob("**/*.rs").scanSync({ cwd: cratesDir })
  const found = new Map<string, string[]>()
  for (const file of [...files].filter((f) => !f.startsWith("target/") && !f.includes("/target/")).sort()) {
    const header = fs.readFileSync(path.join(cratesDir, file), "utf8").split("\n", 20).join("\n")
    for (const entry of COPIED) {
      const copied = new RegExp(`\\b(?:adapted|translated|ported|copied|taken|derived) from [^.]*?${escape(entry.from)}`, "i")
      const lines = new RegExp(`${escape(entry.from)}[\\s\\S]*?\\blines come from it\\b`, "i")
      if (!copied.test(header) && !lines.test(header)) continue
      found.set(entry.project, [...(found.get(entry.project) ?? []), `crates/${file}`])
    }
  }
  return COPIED.filter((entry) => found.has(entry.project)).map((entry) => ({
    heading: `${entry.project} (code copied into crates/)`,
    license: entry.license,
    repository: entry.repository,
    // Each file's first lines name the origin (commit and file) and say what was changed.
    details: [`Files: ${found.get(entry.project)!.join(", ")}`, "Origin and changes: stated in the first lines of each file"],
    texts: readLicensesFolder(entry.texts),
  }))
}

const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")

const linkedNotices = (): Notice[] =>
  LINKED.map((entry) => ({
    heading: entry.name,
    license: entry.license,
    repository: entry.repository,
    details: [],
    texts: readLicensesFolder(entry.texts),
  }))

// ---------- checks and output

const licenseProblem = (heading: string, notice: Notice) => {
  const reviewed = REVIEWED[heading]
  if (reviewed && reviewed.license === notice.license) return undefined
  if (notice.license === "UNKNOWN") return `${heading}: licence unknown`
  try {
    if (isAllowedLicense(notice.license)) return undefined
    return `${heading}: licence "${notice.license}" is not on the allow list`
  } catch (error) {
    return `${heading}: ${(error as Error).message}`
  }
}

// Entries that no package metadata names: the helper in the Windows archives and the library of the download.
const sandboxText = (file: string) => ({
  file,
  text: fs.readFileSync(path.join(cratesDir, "windows-sandbox", file), "utf8").replace(/\r\n/g, "\n").trim(),
})
const extraNotices = (): Notice[] => [
  {
    heading: "OpenAI Codex (in yukioshi-sandbox-windows.exe, Windows only)",
    license: "Apache-2.0",
    repository: "https://github.com/openai/codex",
    details: [],
    texts: [sandboxText("NOTICE"), sandboxText("LICENSE")],
  },
  // LanceDB's packages carry no licence file; the binding is in code search's extra download.
  {
    heading: "LanceDB native library (in the code search download)",
    license: "Apache-2.0",
    repository: "https://github.com/lancedb/lancedb",
    details: [],
    texts: [sandboxText("LICENSE")],
  },
]

const npm = await npmNotices()
const rust = await rustNotices()
const copied = copiedNotices()
const linked = linkedNotices()
const extra = extraNotices()
const all = [...linked, ...rust, ...copied, ...extra, ...npm]

const problems = all.map((n) => licenseProblem(n.heading, n)).filter((p): p is string => p !== undefined)
if (problems.length > 0) {
  console.error("licence check failed, THIRD-PARTY-NOTICES.md was not written:")
  for (const problem of problems) console.error(`  ${problem}`)
  console.error(`allowed licences: ${ALLOWED_LICENSES.join(", ")}`)
  process.exit(1)
}

const section = (title: string, notices: Notice[]) => [
  `## ${title}`,
  "",
  ...notices.flatMap((n) => {
    const lines = [`### ${n.heading}`, "", `- Licence: ${n.license}`, `- Repository: ${n.repository}`]
    for (const detail of n.details) lines.push(`- ${detail}`)
    lines.push("")
    if (n.texts.length === 0) lines.push("licence file not found", "")
    for (const text of n.texts) lines.push(`Licence text (${text.file}):`, "", "``````text", text.text, "``````", "")
    return lines
  }),
]

const reviewedLines = Object.entries(REVIEWED).map(([heading, r]) => `- ${heading}: ${r.license}, ${r.reason}`)
const out: string[] = [
  "# Third-party notices",
  "",
  "YukiOshi Code bundles the open-source software below. Each one is used under its own licence, reproduced here.",
  "",
  "This file is generated. Do not edit it by hand. Regenerate it with `bun run notices` from the repo root.",
  "",
  `Packages listed: ${all.length}`,
  "",
  ...section("Rust crates in yukioshi-agentd, the agent browser and the Windows sandbox launcher", [...linked, ...rust]),
  ...section("Code copied from other projects", [...copied, ...extra]),
  ...section("npm packages in YukiOshi Code", npm),
  "## Reviewed exceptions",
  "",
  "Each licence below was checked by hand, because it is not a software licence in the usual sense or the package metadata names none.",
  "",
  ...reviewedLines,
  "",
]
fs.writeFileSync(outFile, out.join("\n"))

const counts = new Map<string, number>()
for (const n of npm) counts.set(n.license, (counts.get(n.license) ?? 0) + 1)
console.log(`npm packages: ${npm.length}, Rust crates: ${rust.length}, copied projects: ${copied.length}`)
console.log(`without licence file: ${all.filter((n) => n.missingText).map((n) => n.heading).join(", ") || "none"}`)
console.log(`bytes: ${fs.statSync(outFile).size}`)
for (const [l, c] of [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))) console.log(`${c}\t${l}`)
