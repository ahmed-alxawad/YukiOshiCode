#!/usr/bin/env node
// Turns an OpenCode release into the tree YukiOshi Code is built from. See README.md.
//
//   node script/upstream/import.mjs tree <tag>            write the rendered git tree, print its id
//   node script/upstream/import.mjs replace <tag>         first import: swap the packages in this checkout
//   node script/upstream/import.mjs upgrade <old> <new>   three-way merge of two releases into HEAD
//
// OPENCODE_CLONE (default /var/tmp/yukioshi-work/opencode.git) is a clone of OpenCode with its tags.
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { execFileSync, spawnSync } from "node:child_process"
import { dropExcluded } from "./exclude.mjs"

const here = import.meta.dirname
const root = path.resolve(here, "../..")
const clone = process.env.OPENCODE_CLONE ?? "/var/tmp/yukioshi-work/opencode.git"
const lists = JSON.parse(fs.readFileSync(path.join(here, "paths.json"), "utf8"))

// Packages of the OpenCode 1.x fork that the first import removes or replaces.
const LEGACY = ["effect-drizzle-sqlite", "llm", "opencode", "sdk"]
// Published by OpenCode under its own scope and consumed from the registry.
const EXTERNAL = /@opencode\/pty/

const run = (cmd, args, options = {}) =>
  execFileSync(cmd, args, { encoding: "utf8", maxBuffer: 1 << 28, ...options }).trim()

function checkLists(tag) {
  const names = (dir) => run("git", ["-C", clone, "ls-tree", "--name-only", tag, dir]).split("\n")
  const known = { ...lists.keep, ...lists.drop }
  const unknown = names("packages/").filter((p) => !(p in known))
  if (unknown.length) throw new Error(`add to paths.json as keep or drop: ${unknown.join(", ")}`)
}

function editJson(file, edit) {
  const json = JSON.parse(fs.readFileSync(file, "utf8"))
  edit(json)
  fs.writeFileSync(file, JSON.stringify(json, null, 2) + "\n")
}

function ownRootManifest(json) {
  Object.assign(json, {
    name: "yukioshi",
    description: "AI-powered development tool",
    repository: { type: "git", url: "https://github.com/ahmed-alxawad/YukiOshiCode" },
    license: "UNLICENSED",
    author: "YukiOshi (https://yukioshi.com)",
    homepage: "https://yukioshi.com",
  })
  // Listed one by one: packages/ also holds YukiOshi packages that are not ported yet.
  json.workspaces.packages = Object.keys(lists.keep).filter((p) => p.startsWith("packages/"))
  const scripts = ["dev", "typecheck", "typecheck:tsc", "postinstall", "prepare", "test"]
  json.scripts = Object.fromEntries(scripts.filter((s) => s in json.scripts).map((s) => [s, json.scripts[s]]))
}

function files(dir) {
  return fs
    .readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((e) => !e.isDirectory())
    .map((e) => path.relative(dir, path.join(e.parentPath, e.name)))
    .sort()
}

// A package renamed into the fork's scope must exist here, and no upstream scope may be left.
function verify(dir) {
  const manifests = files(dir).filter((f) => /^packages\/[^/]+\/package\.json$/.test(f))
  const read = (f) => JSON.parse(fs.readFileSync(path.join(dir, f), "utf8"))
  const names = new Set(manifests.map((f) => read(f).name))
  for (const f of ["package.json", ...manifests]) {
    const text = fs.readFileSync(path.join(dir, f), "utf8")
    const left = (text.match(/@opencode(-ai)?\/[\w-]+/g) ?? []).filter((n) => !EXTERNAL.test(n))
    if (left.length) throw new Error(`${f}: not renamed: ${left.join(", ")}`)
    const json = read(f)
    for (const deps of [json.dependencies, json.devDependencies, json.peerDependencies])
      for (const [name, version] of Object.entries(deps ?? {}))
        if (String(version).startsWith("workspace:") && !names.has(name))
          throw new Error(`${f}: ${name} is not a kept package`)
  }
}

function render(tag, dest) {
  checkLists(tag)
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "upstream-"))
  try {
    const source = path.join(work, "source")
    fs.mkdirSync(source)
    const present = Object.keys(lists.keep).filter(
      (p) => run("git", ["-C", clone, "ls-tree", "--name-only", tag, p]) !== "",
    )
    const archive = path.join(work, "source.tar")
    run("git", ["-C", clone, "archive", "-o", archive, tag, "--", ...present])
    run("tar", ["-xf", archive, "-C", source])
    dropExcluded(source, lists.exclude)
    run(process.execPath, [path.join(here, "rebrand.mjs"), source, dest])
    editJson(path.join(dest, "package.json"), ownRootManifest)
    editJson(path.join(dest, "packages/cli/package.json"), (json) => {
      json.bin = { yukioshi: "./bin/yukioshi.cjs" }
    })
    verify(dest)
  } finally {
    fs.rmSync(work, { recursive: true, force: true })
  }
}

function withRendered(tag, use) {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "rendered-"))
  try {
    const dir = path.join(work, "tree")
    render(tag, dir)
    return use(dir, work)
  } finally {
    fs.rmSync(work, { recursive: true, force: true })
  }
}

function tree(tag) {
  const gitDir = run("git", ["-C", root, "rev-parse", "--absolute-git-dir"])
  return withRendered(tag, (dir, work) => {
    const env = { ...process.env, GIT_DIR: gitDir, GIT_WORK_TREE: dir, GIT_INDEX_FILE: path.join(work, "index") }
    run("git", ["-c", "core.autocrlf=false", "add", "-A", "-f", "."], { env, cwd: dir })
    return run("git", ["write-tree"], { env, cwd: dir })
  })
}

// Leaves the changes in the working tree; the caller stages and commits the printed paths.
function replace(tag) {
  withRendered(tag, (dir) => {
    for (const name of LEGACY) fs.rmSync(path.join(root, "packages", name), { recursive: true, force: true })
    for (const p of Object.keys(lists.keep)) fs.rmSync(path.join(root, p), { recursive: true, force: true })
    fs.cpSync(dir, root, { recursive: true, verbatimSymlinks: true })
  })
  const touched = [...Object.keys(lists.keep), ...LEGACY.map((n) => `packages/${n}`)]
  run("git", ["-C", root, "add", "-A", "-f", "--", ...touched.filter((p) => tracked(p) || exists(p))])
  console.log(touched.join("\n"))
}

const exists = (p) => fs.existsSync(path.join(root, p))
const tracked = (p) => run("git", ["-C", root, "ls-files", "--", p]) !== ""

function upgrade(oldTag, newTag) {
  if (run("git", ["-C", root, "status", "--porcelain"])) throw new Error("commit your changes first")
  const [base, theirs] = [tree(oldTag), tree(newTag)]
  const merged = spawnSync("git", ["-C", root, "merge-tree", "--write-tree", `--merge-base=${base}`, "HEAD", theirs], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  })
  if (merged.status !== 0 && merged.status !== 1) throw new Error(merged.stderr)
  const [result, ...report] = merged.stdout.split("\n")
  run("git", ["-C", root, "read-tree", "--reset", "-u", result])
  console.log(report.join("\n"))
  console.log(`${newTag} rendered as tree ${theirs}`)
  if (merged.status === 1) console.log("Conflicts are marked in the files. Fix them, then git add them.")
}

const [command, ...tags] = process.argv.slice(2)
const commands = { tree: [1, (t) => console.log(tree(t))], replace: [1, replace], upgrade: [2, upgrade] }
const chosen = commands[command]
if (!chosen || tags.length !== chosen[0]) {
  console.error("usage: import.mjs tree <tag> | replace <tag> | upgrade <old> <new>")
  process.exit(2)
}
chosen[1](...tags)
