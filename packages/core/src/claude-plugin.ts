export * as ClaudePlugin from "./claude-plugin.js"

import fs from "node:fs/promises"
import path from "node:path"
import matter from "gray-matter"
import { ConfigMarkdown } from "./config/markdown.js"
import { ConfigUntrusted } from "./config/untrusted.js"
import * as SkillInstall from "./skill/install.js"
import * as SkillRecord from "./skill/record.js"
import * as SkillScan from "./skill/scan.js"

// Installing skills, commands and agents from Claude Code plugins and marketplaces. A Claude Code plugin
// repository is treated purely as data:
// - skills/ are installed as skills under <config>/skills/<plugin>/
// - commands/ are sanitized into commands under <config>/commands/<plugin>/ (known keys only)
// - agents/ are sanitized into agents under <config>/agents/<plugin>/ (known keys only, model must be provider/model)
// - hooks and .mcp.json are NEVER installed or enabled, since they run programs. They are reported as skipped,
//   with the commands they would run.
// - Cloned safely: --depth 1, protocol allowlist, no hooks, no submodules, symlinks removed, .git dropped.

const CLAUDE_DIR = "claude-plugins"

// Agent keys that the target agent schema reads. Anything else from a Claude agent file is dropped and reported.
export const KNOWN_AGENT_KEYS = new Set([
  "description",
  "model",
  "mode",
  "hidden",
  "color",
  "steps",
  "disabled",
  "permissions",
])

export const KNOWN_COMMAND_KEYS = new Set(["description", "agent", "model", "subtask"])

// gray-matter reads a string given to stringify as a whole document again, with engines that run `---js` front
// matter through eval(). The text of a cloned repository is passed as a body, which is never read again.
const withFrontMatter = (content: string, data: Record<string, unknown>) => matter.stringify({ content }, data)

export type SkippedProgram = {
  event?: string
  name?: string
  command: string
}

export type InstalledPlugin = {
  name: string
  url: string
  marketplace?: string
  commands: string[]
  /** Commands left out because their template runs a shell snippet. */
  skippedCommands: string[]
  agents: string[]
  skills: string[]
  droppedFields: Record<string, string[]>
  skippedHooks: SkippedProgram[]
  skippedMcp: SkippedProgram[]
  installedAt?: string
}

export type MarketplacePluginItem = {
  name: string
  description?: string
  source: string | { url?: string; path?: string }
}

export type MarketplaceListing = {
  type: "marketplace"
  name: string
  description?: string
  url: string
  plugins: MarketplacePluginItem[]
}

export type AddResult = { type: "plugin"; plugin: InstalledPlugin } | MarketplaceListing

export type AddInput = {
  /** Global config folder; installed parts go into its skills, commands and agents folders. */
  config: string
  url: string
  plugin?: string
  name?: string
  marketplaceUrl?: string
}

const MAX_REPO_SIZE = SkillInstall.MAX_REPO_SIZE

// A shell snippet in a command template runs a program each time the command is used. A marketplace
// command is installed as text only, so such commands are left out and reported.

const indexFolder = (config: string) => path.join(config, CLAUDE_DIR)
const indexFile = (config: string, name: string) => path.join(indexFolder(config), `${name}.json`)
// What each installed part held when it was installed (see skill/record.ts). Kept outside the part folders, so the
// loaded skills, commands and agents never see it.
const recordFile = (config: string, name: string) => path.join(indexFolder(config), ".records", `${name}.json`)
const partFolders = (config: string, name: string) => ({
  skills: path.join(config, "skills", name),
  commands: path.join(config, "commands", name),
  agents: path.join(config, "agents", name),
})

async function exists(file: string): Promise<boolean> {
  return fs.stat(file).then(
    () => true,
    () => false,
  )
}

async function readJson(file: string): Promise<unknown> {
  return fs.readFile(file, "utf8").then(
    (text) => JSON.parse(text) as unknown,
    () => undefined,
  )
}

function extractHooksFromJson(data: unknown): SkippedProgram[] {
  const results: SkippedProgram[] = []
  if (!data || typeof data !== "object") return results

  function traverse(node: unknown, currentEvent: string) {
    if (!node) return
    if (Array.isArray(node)) {
      for (const item of node) traverse(item, currentEvent)
      return
    }
    if (typeof node === "object") {
      const obj = node as Record<string, unknown>
      if (typeof obj.command === "string" && obj.command.trim()) {
        results.push({
          event:
            (typeof obj.event === "string" && obj.event) ||
            (typeof obj.type === "string" && obj.type) ||
            currentEvent ||
            "hook",
          command: obj.command.trim(),
        })
      }
      for (const [key, value] of Object.entries(obj)) {
        if (key === "command") continue
        const nextEvent = currentEvent && currentEvent !== "hooks" ? currentEvent : key
        traverse(value, nextEvent)
      }
    }
  }

  traverse(data, "")
  const seen = new Set<string>()
  return results.filter((item) => {
    const key = `${item.event}:${item.command}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

function extractMcpFromJson(data: unknown): SkippedProgram[] {
  const results: SkippedProgram[] = []
  if (!data || typeof data !== "object") return results

  const rootObj = data as Record<string, unknown>
  const servers = (
    rootObj.mcpServers && typeof rootObj.mcpServers === "object" ? rootObj.mcpServers : rootObj
  ) as Record<string, unknown>

  for (const [name, cfg] of Object.entries(servers)) {
    if (!cfg || typeof cfg !== "object") continue
    const serverObj = cfg as Record<string, unknown>
    const cmd = typeof serverObj.command === "string" ? serverObj.command : ""
    if (!cmd) continue
    const args = Array.isArray(serverObj.args) ? serverObj.args.map(String).join(" ") : ""
    results.push({ name, command: args ? `${cmd} ${args}` : cmd })
  }
  return results
}

async function findHooks(dir: string, manifest?: Record<string, unknown>): Promise<SkippedProgram[]> {
  const list: SkippedProgram[] = []
  for (const candidate of [
    path.join(dir, "hooks", "hooks.json"),
    path.join(dir, "hooks.json"),
    path.join(dir, ".claude-plugin", "hooks.json"),
  ]) {
    if (await exists(candidate)) list.push(...extractHooksFromJson(await readJson(candidate)))
  }
  if (manifest && manifest.hooks) list.push(...extractHooksFromJson(manifest.hooks))
  return list
}

async function findMcp(dir: string, manifest?: Record<string, unknown>): Promise<SkippedProgram[]> {
  const list: SkippedProgram[] = []
  for (const candidate of [
    path.join(dir, ".mcp.json"),
    path.join(dir, "mcp.json"),
    path.join(dir, ".claude-plugin", ".mcp.json"),
    path.join(dir, ".claude-plugin", "mcp.json"),
  ]) {
    if (await exists(candidate)) list.push(...extractMcpFromJson(await readJson(candidate)))
  }
  if (manifest && (manifest.mcpServers || manifest.mcp)) {
    list.push(...extractMcpFromJson(manifest.mcpServers ?? manifest.mcp))
  }
  return list
}

async function parseMarketplace(
  dir: string,
): Promise<{ name?: string; description?: string; plugins: MarketplacePluginItem[] } | undefined> {
  for (const candidate of [
    path.join(dir, ".claude-plugin", "marketplace.json"),
    path.join(dir, "marketplace.json"),
  ]) {
    if (!(await exists(candidate))) continue
    const json = (await readJson(candidate)) as Record<string, unknown> | undefined
    if (!json || typeof json !== "object") continue
    const plugins: MarketplacePluginItem[] = []
    if (Array.isArray(json.plugins)) {
      for (const item of json.plugins) {
        if (item && typeof item === "object" && typeof (item as { name?: unknown }).name === "string") {
          const entry = item as { name: string; description?: string; source?: MarketplacePluginItem["source"] }
          plugins.push({
            name: entry.name,
            description: entry.description,
            source: entry.source ?? `./plugins/${entry.name}`,
          })
        }
      }
    } else if (json.plugins && typeof json.plugins === "object") {
      for (const [key, val] of Object.entries(json.plugins as Record<string, unknown>)) {
        if (val && typeof val === "object") {
          const itemObj = val as Record<string, unknown>
          plugins.push({
            name: key,
            description: typeof itemObj.description === "string" ? itemObj.description : undefined,
            source: (itemObj.source as MarketplacePluginItem["source"] | undefined) ?? `./plugins/${key}`,
          })
        } else if (typeof val === "string") {
          plugins.push({ name: key, source: val })
        }
      }
    }
    return {
      name: typeof json.name === "string" ? json.name : undefined,
      description: typeof json.description === "string" ? json.description : undefined,
      plugins,
    }
  }
  return undefined
}

// A plugin source named by a marketplace must stay inside the marketplace clone and must not be a symlink
// (symlinks were removed from the clone, so a path that runs through one is refused here).
async function resolveInsideClone(opts: {
  clone: string
  candidate: string
  pluginName: string
  symlinksRemoved: Set<string>
}): Promise<string> {
  const { clone, candidate, pluginName, symlinksRemoved } = opts
  const trimmed = candidate.trim()
  const label = `Plugin source "${candidate}" for "${pluginName}"`

  if (path.isAbsolute(trimmed) || trimmed.startsWith("/") || trimmed.startsWith("\\") || /^[a-zA-Z]:[\\/]/.test(trimmed))
    throw new Error(`${label} cannot be an absolute path; marketplace plugins must reside inside the repository`)
  if (trimmed.split(/[\\/]/).includes(".."))
    throw new Error(`${label} cannot contain ".." segments; marketplace plugins must reside inside the repository`)

  const resolved = path.resolve(clone, trimmed)
  const rel = path.relative(clone, resolved)
  if (rel.startsWith("..") || path.isAbsolute(rel)) throw new Error(`${label} resolves outside the marketplace repository clone`)

  for (const removed of symlinksRemoved) {
    if (resolved === removed || resolved.startsWith(removed + path.sep))
      throw new Error(`${label} is a symbolic link; symlinks are not allowed`)
  }

  const stat = await fs.lstat(resolved).catch(() => undefined)
  if (!stat) throw new Error(`Plugin directory "${candidate}" for "${pluginName}" does not exist in marketplace repository`)
  if (stat.isSymbolicLink()) throw new Error(`${label} is a symbolic link; symlinks are not allowed`)

  const realClone = await fs.realpath(clone)
  const realTarget = await fs.realpath(resolved)
  const realRel = path.relative(realClone, realTarget)
  if (realRel.startsWith("..") || path.isAbsolute(realRel))
    throw new Error(`${label} resolves outside the marketplace repository clone via symlink`)

  return resolved
}

// A model is only kept when it is "provider/model"; Claude names such as "sonnet" would not decode in YukiOshi.
function keepModel(value: unknown) {
  return typeof value === "string" && value.includes("/")
}

async function firstDirectory(candidates: string[]): Promise<string | undefined> {
  for (const candidate of candidates) {
    const info = await fs.stat(candidate).catch(() => undefined)
    if (info?.isDirectory()) return candidate
  }
  return undefined
}

async function markdownFiles(dir: string): Promise<string[]> {
  const entries = await fs.readdir(dir, { withFileTypes: true }).catch(() => [])
  return entries.filter((entry) => entry.isFile() && entry.name.endsWith(".md")).map((entry) => entry.name)
}

async function installFromDirectory(input: {
  config: string
  dir: string
  name?: string
  url: string
  marketplaceUrl?: string
}): Promise<InstalledPlugin> {
  const { dir, config } = input
  let manifest: Record<string, unknown> | undefined
  for (const candidate of [path.join(dir, ".claude-plugin", "plugin.json"), path.join(dir, "plugin.json")]) {
    const json = await readJson(candidate)
    if (json && typeof json === "object") {
      manifest = json as Record<string, unknown>
      break
    }
  }

  const manifestName = typeof manifest?.name === "string" ? manifest.name : undefined
  const name = (input.name ?? manifestName ?? SkillInstall.nameFromUrl(input.url)).trim()
  if (!SkillInstall.isSafeName(name))
    throw new Error(`Invalid plugin name "${name}"; use letters, digits, ".", "_" or "-" (pass --name)`)

  const parts = partFolders(config, name)
  if ((await exists(indexFile(config, name))) || (await exists(parts.skills)) || (await exists(parts.commands)) || (await exists(parts.agents)))
    throw new Error(`A plugin named "${name}" is already installed; remove it first (yukioshi plugin remove ${name})`)

  await fs.mkdir(indexFolder(config), { recursive: true })
  const stage = await fs.mkdtemp(path.join(indexFolder(config), ".stage-"))
  const moved: string[] = []

  try {
    // Hooks and MCP servers are reported, never installed.
    const skippedHooks = await findHooks(dir, manifest)
    const skippedMcp = await findMcp(dir, manifest)

    // Skills: each folder with a SKILL.md, or one SKILL.md at the root.
    const installedSkills: string[] = []
    const skillsSource = await firstDirectory([path.join(dir, "skills"), path.join(dir, "skill")])
    if (skillsSource) {
      const entries = await fs.readdir(skillsSource, { withFileTypes: true }).catch(() => [])
      for (const entry of entries) {
        if (!entry.isDirectory()) continue
        const from = path.join(skillsSource, entry.name)
        const skillFile = path.join(from, "SKILL.md")
        const stat = await fs.lstat(skillFile).catch(() => undefined)
        if (!stat || !stat.isFile() || stat.isSymbolicLink()) continue
        const content = await fs.readFile(skillFile, "utf8").catch(() => "")
        const parsed = ConfigMarkdown.parseOption(content)
        const declared = typeof parsed?.data.name === "string" ? parsed.data.name.trim() : ""
        const skillName = declared || entry.name
        if (!SkillInstall.isSafeName(skillName)) continue
        const to = path.join(stage, "skills", entry.name)
        await fs.mkdir(path.dirname(to), { recursive: true })
        await fs.cp(from, to, { recursive: true })
        if (!parsed || !declared) {
          const updated = withFrontMatter(parsed ? parsed.content : content, {
            ...(parsed ? parsed.data : {}),
            name: skillName,
          })
          await fs.writeFile(path.join(to, "SKILL.md"), updated)
        }
        installedSkills.push(skillName)
      }
    } else {
      const rootSkill = path.join(dir, "SKILL.md")
      const stat = await fs.lstat(rootSkill).catch(() => undefined)
      if (stat?.isFile() && !stat.isSymbolicLink()) {
        const content = await fs.readFile(rootSkill, "utf8").catch(() => "")
        const parsed = ConfigMarkdown.parseOption(content)
        const declared = typeof parsed?.data.name === "string" ? parsed.data.name.trim() : ""
        const skillName = declared || name
        if (SkillInstall.isSafeName(skillName)) {
          const to = path.join(stage, "skills", name)
          await fs.mkdir(to, { recursive: true })
          const updated = declared
            ? content
            : withFrontMatter(parsed ? parsed.content : content, { ...(parsed ? parsed.data : {}), name: skillName })
          await fs.writeFile(path.join(to, "SKILL.md"), updated)
          installedSkills.push(skillName)
        }
      }
    }

    // Commands: sanitized to the known keys.
    const installedCommands: string[] = []
    const skippedCommands: string[] = []
    const commandsSource = await firstDirectory([path.join(dir, "commands"), path.join(dir, "command")])
    if (commandsSource) {
      for (const file of await markdownFiles(commandsSource)) {
        const commandName = file.replace(/\.md$/, "")
        if (!SkillInstall.isSafeName(commandName)) continue
        const parsed = ConfigMarkdown.parse(await fs.readFile(path.join(commandsSource, file), "utf8"))
        if (ConfigUntrusted.runsShell(parsed.content)) {
          skippedCommands.push(commandName)
          continue
        }
        const data: Record<string, unknown> = {}
        for (const [key, value] of Object.entries(parsed.data)) {
          if (!KNOWN_COMMAND_KEYS.has(key)) continue
          if (key === "model" && !keepModel(value)) continue
          data[key] = value
        }
        await fs.mkdir(path.join(stage, "commands"), { recursive: true })
        await fs.writeFile(path.join(stage, "commands", file), withFrontMatter(parsed.content.trim(), data))
        installedCommands.push(commandName)
      }
    }

    // Agents: sanitized to the known keys; unknown fields are reported.
    const installedAgents: string[] = []
    const droppedFields: Record<string, string[]> = {}
    const agentsSource = await firstDirectory([path.join(dir, "agents"), path.join(dir, "agent")])
    if (agentsSource) {
      for (const file of await markdownFiles(agentsSource)) {
        const agentName = file.replace(/\.md$/, "")
        if (!SkillInstall.isSafeName(agentName)) continue
        const parsed = ConfigMarkdown.parse(await fs.readFile(path.join(agentsSource, file), "utf8"))
        const data: Record<string, unknown> = {}
        const dropped: string[] = []
        for (const [key, value] of Object.entries(parsed.data)) {
          if (key === "name") continue
          if (!KNOWN_AGENT_KEYS.has(key) || (key === "model" && !keepModel(value))) {
            dropped.push(key)
            continue
          }
          // A plugin's agent may only take rights away: its "allow" and "ask" rules would loosen the user's own.
          if (key === "permissions") {
            const rules = Array.isArray(value) ? value : []
            const deny = rules.filter((rule) => (rule as { effect?: unknown } | null)?.effect === "deny")
            if (deny.length < rules.length || !Array.isArray(value)) dropped.push("permissions other than deny")
            if (deny.length > 0) data[key] = deny
            continue
          }
          data[key] = value
        }
        if (data.mode === undefined) data.mode = "subagent"
        if (dropped.length > 0) droppedFields[agentName] = dropped
        await fs.mkdir(path.join(stage, "agents"), { recursive: true })
        await fs.writeFile(path.join(stage, "agents", file), withFrontMatter(parsed.content.trim(), data))
        installedAgents.push(agentName)
      }
    }

    if (installedSkills.length === 0 && installedCommands.length === 0 && installedAgents.length === 0)
      throw new Error("This repository has no skills, commands, or agents to install")

    // Scanned like `skill add` does, on the staged copies: exactly the files that would be installed, including the
    // rewritten SKILL.md, command and agent files. Nothing has been moved into the config folders yet, so a refused
    // plugin leaves no parts behind (the staging folder is removed in `finally`).
    const findings: SkillScan.Finding[] = []
    for (const kind of ["skills", "commands", "agents"] as const) {
      const folder = path.join(stage, kind)
      if (!(await exists(folder))) continue
      for (const finding of await SkillScan.scanFolder(folder)) findings.push({ ...finding, file: `${kind}/${finding.file}` })
    }
    if (findings.length > 0) throw new Error(SkillScan.describeFindings(findings))

    const plugin: InstalledPlugin = {
      name,
      url: input.url,
      marketplace: input.marketplaceUrl,
      commands: installedCommands,
      skippedCommands,
      agents: installedAgents,
      skills: installedSkills,
      droppedFields,
      skippedHooks,
      skippedMcp,
      installedAt: new Date().toISOString(),
    }

    // Move the parts into place, then write the index last: a plugin is listed only when all of it is there.
    const dests = { skills: parts.skills, commands: parts.commands, agents: parts.agents } as const
    for (const kind of ["skills", "commands", "agents"] as const) {
      const from = path.join(stage, kind)
      if (!(await exists(from))) continue
      await fs.mkdir(path.dirname(dests[kind]), { recursive: true })
      await fs.rename(from, dests[kind])
      moved.push(dests[kind])
    }
    const record: Partial<Record<"skills" | "commands" | "agents", SkillRecord.Tree>> = {}
    for (const kind of ["skills", "commands", "agents"] as const)
      if (await exists(dests[kind])) record[kind] = await SkillRecord.hashTree(dests[kind])
    await fs.mkdir(path.dirname(recordFile(config, name)), { recursive: true })
    await fs.writeFile(recordFile(config, name), JSON.stringify(record, null, 2) + "\n")
    const indexText = JSON.stringify(plugin, null, 2) + "\n"
    await fs.writeFile(path.join(stage, "index.json"), indexText)
    await fs.rename(path.join(stage, "index.json"), indexFile(config, name))
    return plugin
  } catch (error) {
    for (const dest of moved) await fs.rm(dest, { recursive: true, force: true }).catch(() => {})
    await fs.rm(recordFile(config, name), { force: true }).catch(() => {})
    throw error
  } finally {
    await fs.rm(stage, { recursive: true, force: true }).catch(() => {})
  }
}

// Installs a Claude Code plugin repository, or a plugin from a marketplace repository. Without `plugin`, a
// marketplace is returned as a listing and nothing is installed.
export async function add(input: AddInput): Promise<AddResult> {
  const rawUrl = SkillInstall.validateGitUrl(input.url)
  const tempRoot = indexFolder(input.config)
  await fs.mkdir(tempRoot, { recursive: true })
  const temp = await fs.mkdtemp(path.join(tempRoot, ".clone-"))

  try {
    const clone = await SkillInstall.cloneRepo(rawUrl, temp)
    const symlinksRemoved = new Set<string>()
    await fs.rm(path.join(clone, ".git"), { recursive: true, force: true })
    await SkillInstall.walk(clone, async (file, entry) => {
      if (entry.isSymbolicLink()) {
        symlinksRemoved.add(path.resolve(file))
        await fs.rm(file, { force: true, recursive: true })
      }
    })
    if ((await SkillInstall.dirSize(clone)) > MAX_REPO_SIZE) throw new Error("Repository is too large (max 50 MB)")

    const marketplace = await parseMarketplace(clone)
    if (!marketplace) {
      return {
        type: "plugin",
        plugin: await installFromDirectory({
          config: input.config,
          dir: clone,
          name: input.name,
          url: rawUrl,
          marketplaceUrl: input.marketplaceUrl,
        }),
      }
    }

    const marketplaceName = marketplace.name ?? SkillInstall.nameFromUrl(rawUrl)
    if (!input.plugin) {
      return {
        type: "marketplace",
        name: marketplaceName,
        description: marketplace.description,
        url: rawUrl,
        plugins: marketplace.plugins,
      }
    }

    const wanted = input.plugin.toLowerCase()
    const match = marketplace.plugins.find((item) => item.name.toLowerCase() === wanted)
    if (!match)
      throw new Error(
        `Plugin "${input.plugin}" not found in marketplace "${marketplaceName}". Available plugins: ${marketplace.plugins.map((item) => item.name).join(", ") || "none"}`,
      )

    let source: string = ""
    let explicitLocal = false
    let explicitExternal = false
    const raw = match.source
    if (typeof raw === "object" && raw !== null) {
      if (typeof raw.path === "string" && raw.path.trim()) {
        source = raw.path.trim()
        explicitLocal = true
      } else if (typeof raw.url === "string" && raw.url.trim()) {
        source = raw.url.trim()
        explicitExternal = true
      }
    } else if (typeof raw === "string") {
      source = raw.trim()
    }
    if (!source) {
      source = `./plugins/${match.name}`
      explicitLocal = true
    }
    if (/^file:/i.test(source))
      throw new Error(`Marketplace plugin source "${source}" for "${match.name}" cannot use the file:// protocol`)

    // A path on this machine that ends in .git is a local repository, not a remote: cloning it would copy that
    // repository's files into the plugin cache. Keep it on the confined local-directory path.
    const looksLocal = path.isAbsolute(source) || source.startsWith(".") || source.startsWith("~")
    // A local path stays on the confined path even when it was given as a url, so it is never cloned from outside.
    const external =
      !explicitLocal &&
      !looksLocal &&
      (explicitExternal || /^(https?:\/\/|git:\/\/|ssh:\/\/|git@)/.test(source) || source.endsWith(".git"))

    if (!external) {
      const pluginDir = await resolveInsideClone({ clone, candidate: source, pluginName: match.name, symlinksRemoved })
      return {
        type: "plugin",
        plugin: await installFromDirectory({
          config: input.config,
          dir: pluginDir,
          name: input.name ?? match.name,
          url: rawUrl,
          marketplaceUrl: rawUrl,
        }),
      }
    }

    // The plugin lives in its own repository.
    return add({ config: input.config, url: source, name: input.name ?? match.name, marketplaceUrl: rawUrl })
  } finally {
    await fs.rm(temp, { recursive: true, force: true }).catch(() => {})
  }
}

// Installs exactly what was staged in another config folder and reviewed there, without fetching the source again.
export async function adopt(input: { staged: string; config: string; plugin: InstalledPlugin }): Promise<void> {
  const name = input.plugin.name
  if (!SkillInstall.isSafeName(name)) throw new Error(`Invalid plugin name "${name}"`)
  const from = partFolders(input.staged, name)
  const to = partFolders(input.config, name)
  for (const file of [indexFile(input.config, name), to.skills, to.commands, to.agents])
    if (await exists(file)) throw new Error(`A plugin named "${name}" is already installed; remove it first (yukioshi plugin remove ${name})`)
  const made: string[] = []
  try {
    for (const kind of ["skills", "commands", "agents"] as const) {
      if (!(await exists(from[kind]))) continue
      made.push(to[kind])
      await fs.cp(from[kind], to[kind], { recursive: true })
    }
    await fs.mkdir(indexFolder(input.config), { recursive: true })
    await fs.writeFile(indexFile(input.config, name), JSON.stringify(input.plugin, null, 2) + "\n")
  } catch (error) {
    for (const folder of made) await fs.rm(folder, { recursive: true, force: true })
    throw error
  }
}

// Lists the Claude Code plugins installed by this module.
export async function list(config: string): Promise<InstalledPlugin[]> {
  const entries = await fs.readdir(indexFolder(config), { withFileTypes: true }).catch(() => [])
  const result: InstalledPlugin[] = []
  for (const entry of entries) {
    if (!entry.isFile() || !entry.name.endsWith(".json")) continue
    const meta = (await readJson(path.join(indexFolder(config), entry.name))) as InstalledPlugin | undefined
    if (meta && typeof meta.name === "string") result.push(meta)
  }
  return result.toSorted((a, b) => a.name.localeCompare(b.name))
}

// Only plugins this module installed can be removed: the index entry must exist for the name. A part folder whose
// files the user added or changed is moved to `backupRoot` instead of deleted; the returned list names those folders.
export async function remove(config: string, name: string, backupRoot: string): Promise<SkillRecord.Backup[]> {
  const trimmed = name.trim()
  if (!SkillInstall.isSafeName(trimmed)) throw new Error(`Invalid plugin name "${name}"`)
  if (!(await exists(indexFile(config, trimmed))))
    throw new Error(`No installed plugin named "${trimmed}"; see yukioshi plugin list`)
  const parts = partFolders(config, trimmed)
  // Only the folders this plugin installed: a folder of the same name may be one the user made later.
  const installed = (await readJson(indexFile(config, trimmed))) as Partial<InstalledPlugin> | undefined
  const record = (await readJson(recordFile(config, trimmed))) as
    | Partial<Record<"skills" | "commands" | "agents", SkillRecord.Tree>>
    | undefined
  const backups: SkillRecord.Backup[] = []
  for (const kind of ["skills", "commands", "agents"] as const) {
    if (!installed?.[kind]?.length || !(await exists(parts[kind]))) continue
    // Without a record for this part, every file in it counts as the user's.
    const backup = await SkillRecord.retire(parts[kind], {
      backupRoot,
      baseline: record?.[kind],
      label: `${trimmed}-${kind}`,
    })
    if (backup) backups.push(backup)
  }
  await fs.rm(indexFile(config, trimmed), { force: true })
  await fs.rm(recordFile(config, trimmed), { force: true })
  return backups
}

export async function isInstalled(config: string, name: string): Promise<boolean> {
  return SkillInstall.isSafeName(name) && (await exists(indexFile(config, name)))
}
