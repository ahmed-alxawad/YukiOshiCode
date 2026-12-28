export * as ConfigNormalize from "./normalize.js"

import { isDeepStrictEqual } from "node:util"
import { isRecord } from "@yukioshi/util/record"
import { Option, Schema } from "effect"
import { Info } from "@yukioshi/schema/config"
import { ConfigAgent } from "@yukioshi/schema/config/agent"
import { ConfigCommand } from "@yukioshi/schema/config/command"
import { ConfigCompaction } from "@yukioshi/schema/config/compaction"
import { ConfigShellOptions } from "@yukioshi/schema/config/shell-options"
import { ConfigFormatter } from "@yukioshi/schema/config/formatter"
import { ConfigLSP } from "@yukioshi/schema/config/lsp"
import { ConfigMedia } from "@yukioshi/schema/config/media"
import { ConfigModel } from "@yukioshi/schema/config/model"
import { ConfigHooks } from "@yukioshi/schema/config/hooks"
import { ConfigIdentity } from "@yukioshi/schema/config/identity"
import { ConfigMCP } from "@yukioshi/schema/config/mcp"
import { ConfigPlugin } from "@yukioshi/schema/config/plugin"
import { ConfigPolicy } from "@yukioshi/schema/config/policy"
import { ConfigProvider } from "@yukioshi/schema/config/provider"
import { ConfigReference } from "@yukioshi/schema/config/reference"
import { ConfigExperimental } from "@yukioshi/schema/config/experimental"
import { Permission } from "@yukioshi/schema/permission"
import { ConfigAgentV1 } from "../v1/config/agent.js"
import { ConfigCommandV1 } from "../v1/config/command.js"
import { ConfigMCPV1 } from "../v1/config/mcp.js"
import { ConfigPermissionV1 } from "../v1/config/permission.js"
import { ConfigPluginV1 } from "../v1/config/plugin.js"
import { ConfigProviderV1 } from "../v1/config/provider.js"
import { ConfigMigrateV1 } from "../v1/config/migrate.js"
import { ConfigAgentTools } from "./agent-tools.js"
import { PositiveInt } from "../schema.js"

export interface Diagnostic {
  readonly kind: "conflict" | "invalid" | "removed" | "unsupported"
  readonly path: readonly string[]
  readonly message: string
}

export type Result =
  | {
      readonly type: "normalized"
      readonly encoded: Readonly<Record<string, unknown>>
      readonly diagnostics: readonly Diagnostic[]
    }
  | { readonly type: "rejected"; readonly diagnostics: readonly Diagnostic[] }

const options = { errors: "all", onExcessProperty: "ignore" } as const
const unsupportedTopLevel = ["logLevel", "server", "layout"] as const
const unsupportedExperimental = [
  "disable_paste_summary",
  "batch_tool",
  "openTelemetry",
  "primary_tools",
  "continue_loop_on_deny",
] as const
const unsupportedProvider = ["id", "whitelist", "blacklist"] as const
const unsupportedModel = [
  "release_date",
  "attachment",
  "reasoning",
  "reasoning_options",
  "temperature",
  "experimental",
] as const
const LegacyAutoupdate = Schema.Literals([true, false, "notify"])
// Settings copied by name in normalize, not by the generic pass at its end.
const nativeAtomicKeys = new Set([
  "$schema",
  "shell",
  "default_agent",
  "share",
  "enterprise",
  "username",
  "timezone",
  "automations",
  "snapshots",
  "media",
  "tool_output",
  "websearch",
  "worktree",
  "warming",
])

export function normalize(input: unknown): Result {
  if (!isRecord(input))
    return {
      type: "rejected",
      diagnostics: [
        { kind: "invalid", path: ["$"], message: "rejected configuration because its root is not an object" },
      ],
    }

  const diagnostics: Diagnostic[] = []
  const encoded: Record<string, unknown> = {}
  unsupportedTopLevel.forEach((key) => unsupportedIfPresent(input, key, [key], diagnostics))

  const legacySnapshots = own(input, "snapshot")
    ? decodeEncoded(Schema.Boolean, input.snapshot, ["snapshot"], diagnostics)
    : undefined
  const legacyUpdate = own(input, "autoupdate")
    ? decodeValue(LegacyAutoupdate, input.autoupdate, ["autoupdate"], diagnostics)
    : undefined
  const nativeUpdate = own(input, "update")
    ? decodeEncoded(Info.fields.update, input.update, ["update"], diagnostics)
    : undefined
  const legacyShare = own(input, "autoshare")
    ? decodeValue(Schema.Boolean, input.autoshare, ["autoshare"], diagnostics) === true
      ? "auto"
      : undefined
    : undefined
  const legacyMedia = own(input, "attachment")
    ? decodeEncoded(ConfigMedia.Info, input.attachment, ["attachment"], diagnostics)
    : undefined
  if (legacyMedia !== undefined) encoded.media = legacyMedia
  if (legacySnapshots !== undefined) encoded.snapshots = legacySnapshots
  const migratedUpdate =
    legacyUpdate === false
      ? "disable"
      : legacyUpdate === "notify"
        ? "notify"
        : legacyUpdate === true
          ? "auto"
          : undefined
  const update = prefer(migratedUpdate, nativeUpdate, ["update"], diagnostics)
  if (update !== undefined) encoded.update = update
  if (legacyShare !== undefined) encoded.share = legacyShare

  const legacyReferences = decodeMap(input.reference, ConfigReference.Entry, ["reference"], diagnostics, decodeEncoded)
  const nativeReferences = decodeMap(
    input.references,
    ConfigReference.Entry,
    ["references"],
    diagnostics,
    decodeEncoded,
  )
  mergeMap(
    encoded,
    "references",
    legacyReferences,
    nativeReferences,
    isRecord(input.reference) || isRecord(input.references),
    diagnostics,
  )

  const legacyCommands = decodeMap(input.command, ConfigCommandV1.Info, ["command"], diagnostics, decodeValue)
  diagnoseSelectionMap(input.command, ["command"], diagnostics)
  const migratedCommands = mapValues(legacyCommands, (value) =>
    canonical(ConfigCommand.Info, ConfigMigrateV1.migrateCommand(value)),
  )
  const nativeCommands = decodeMap(input.commands, ConfigCommand.Info, ["commands"], diagnostics, decodeEncoded)
  mergeMap(
    encoded,
    "commands",
    migratedCommands,
    nativeCommands,
    isRecord(input.command) || isRecord(input.commands),
    diagnostics,
  )

  const legacyAgents = mapValues(
    decodeMap(
      claudeAgents(input.agent, ["agent"], diagnostics),
      ConfigAgentV1.Info,
      ["agent"],
      diagnostics,
      decodeValue,
    ),
    (value) => canonical(ConfigAgent.Info, ConfigMigrateV1.migrateAgent(value)),
  )
  const legacySmallModel = own(input, "small_model")
    ? decodeValue(Schema.String, input.small_model, ["small_model"], diagnostics)
    : undefined
  const migratedSmallModel = ConfigMigrateV1.modelSelection(legacySmallModel)
  if (legacySmallModel && !migratedSmallModel)
    diagnostics.push({
      kind: "unsupported",
      path: ["small_model"],
      message: "omitted unsupported legacy model reference",
    })
  if (migratedSmallModel)
    legacyAgents.title = {
      model: migratedSmallModel,
      ...legacyAgents.title,
    }
  const modeAgents = mapValues(
    decodeMap(claudeAgents(input.mode, ["mode"], diagnostics), ConfigAgentV1.Info, ["mode"], diagnostics, decodeValue),
    (value) => canonical(ConfigAgent.Info, ConfigMigrateV1.migrateAgent({ ...value, mode: "primary" })),
  )
  const migratedAgents = mergeMaps(legacyAgents, modeAgents, ["agents"], diagnostics)
  const nativeAgents = decodeMap(
    isRecord(input.agents)
      ? mapValues(input.agents, (agent) =>
          isRecord(agent) && agent.permissions !== undefined
            ? { ...agent, permissions: renameTools(agent.permissions) }
            : agent,
        )
      : input.agents,
    ConfigAgent.Info,
    ["agents"],
    diagnostics,
    decodeEncoded,
  )
  diagnoseAgentUnsupported(input.agent, ["agent"], diagnostics)
  diagnoseAgentUnsupported(input.mode, ["mode"], diagnostics)
  mergeMap(
    encoded,
    "agents",
    migratedAgents,
    nativeAgents,
    migratedSmallModel !== undefined || isRecord(input.agent) || isRecord(input.mode) || isRecord(input.agents),
    diagnostics,
  )

  const legacyProviders = migrateProviders(input.provider, diagnostics)
  const nativeProviders = decodeMap(input.providers, ConfigProvider.Info, ["providers"], diagnostics, decodeEncoded)
  mergeMap(
    encoded,
    "providers",
    legacyProviders,
    nativeProviders,
    isRecord(input.provider) || isRecord(input.providers),
    diagnostics,
  )

  const identities = decodeMap(input.identities, ConfigIdentity.Info, ["identities"], diagnostics, decodeEncoded)
  if (Object.keys(identities).length || isRecord(input.identities)) encoded.identities = identities

  const toolRules = migrateTools(input.tools, diagnostics)
  const permissionRules = migratePermissions(input.permission, diagnostics)
  const nativePermissions = decodeList(
    renameTools(input.permissions),
    Permission.Rule,
    ["permissions"],
    diagnostics,
    decodeEncoded,
  )
  const permissions = [...toolRules, ...permissionRules, ...nativePermissions]
  if (permissions.length || Array.isArray(input.permissions)) encoded.permissions = permissions

  const legacyPlugins = decodeList(input.plugin, ConfigPluginV1.Spec, ["plugin"], diagnostics, decodeValue).map(
    (plugin) => (typeof plugin === "string" ? plugin : { package: plugin[0], options: plugin[1] }),
  )
  const nativePlugins = decodeList(input.plugins, ConfigPlugin.Plugin, ["plugins"], diagnostics, decodeEncoded)
  if (legacyPlugins.length || nativePlugins.length || Array.isArray(input.plugin) || Array.isArray(input.plugins))
    encoded.plugins = [...legacyPlugins, ...nativePlugins]

  normalizeSkills(input, encoded, diagnostics)
  normalizeMcp(input, encoded, diagnostics)
  normalizeCompaction(input, encoded, diagnostics)
  normalizePolicies(input, encoded, diagnostics)
  normalizeExperimental(input, encoded, diagnostics)
  normalizeLegacyKeys(input, encoded, diagnostics)
  normalizeWatcher(input, encoded, diagnostics)
  explainRemovedBrowserEngine(input, diagnostics)
  normalizeSelection("formatter", input, encoded, diagnostics)
  normalizeSelection("lsp", input, encoded, diagnostics)

  const model = own(input, "model")
    ? decodeValue(ConfigModel.Selection, input.model, ["model"], diagnostics)
    : undefined
  if (model) encoded.model = { ...model, providerID: ConfigMigrateV1.providerID(model.providerID) }

  const nativeAtomic = {
    $schema: Info.fields.$schema,
    shell: Info.fields.shell,
    default_agent: Info.fields.default_agent,
    share: Info.fields.share,
    enterprise: Info.fields.enterprise,
    username: Info.fields.username,
    timezone: Info.fields.timezone,
    automations: Info.fields.automations,
    snapshots: Info.fields.snapshots,
    media: Info.fields.media,
    tool_output: Info.fields.tool_output,
    websearch: Info.fields.websearch,
    worktree: Info.fields.worktree,
    warming: Info.fields.warming,
  }
  Object.entries(nativeAtomic).forEach(([key, schema]) => {
    if (!own(input, key)) return
    // 0.4.2 wrote the shell backend as an object under `shell`; it is `shell_options` now (handled below).
    if (key === "shell" && isRecord(input.shell)) return
    const value = decodeEncoded(schema, input[key], [key], diagnostics)
    if (value === undefined) return
    overlay(encoded, key, value, [key], diagnostics)
  })

  // The backend, its docker or ssh block and the kill setting. A native `shell_options` value wins over the legacy one.
  const legacyShellOptions = isRecord(input.shell)
    ? decodeEncoded(ConfigShellOptions.Info, input.shell, ["shell"], diagnostics)
    : undefined
  const nativeShellOptions = own(input, "shell_options")
    ? decodeEncoded(ConfigShellOptions.Info, input.shell_options, ["shell_options"], diagnostics)
    : undefined
  const shellOptions = prefer(legacyShellOptions, nativeShellOptions, ["shell_options"], diagnostics)
  if (shellOptions !== undefined) encoded.shell_options = shellOptions

  const instructions = decodeList(input.instructions, Schema.String, ["instructions"], diagnostics, decodeEncoded)
  if (instructions.length || Array.isArray(input.instructions)) encoded.instructions = instructions

  // Every other setting the schema knows is copied as it is, so none is dropped silently. A name the schema does not
  // know is reported, and the rest of the file still loads.
  const translatedKeys = new Set([
    "$schema",
    "agent",
    "disabled_providers",
    "enabled_providers",
    "lsp_tool",
    "subagent_depth",
    "web_search",
    "agents",
    "attachment",
    "autoshare",
    "autoupdate",
    "command",
    "commands",
    "compaction",
    "experimental",
    "formatter",
    "identities",
    "instructions",
    "lsp",
    "mcp",
    "mode",
    "model",
    "permission",
    "permissions",
    "plugin",
    "plugins",
    "policies",
    "provider",
    "providers",
    "reference",
    "references",
    "shell_options",
    "skills",
    "small_model",
    "snapshot",
    "tools",
    "update",
    "watcher",
  ])
  for (const key of Object.keys(input)) {
    if (translatedKeys.has(key) || (unsupportedTopLevel as readonly string[]).includes(key)) continue
    if (Object.hasOwn(Info.fields, key)) {
      if (key === "hooks") unknownHookEvents(input[key], ConfigHooks.Info.fields, [key], diagnostics)
      if (own(encoded, key) || nativeAtomicKeys.has(key)) continue
      const field = (Info.fields as Record<string, Schema.Codec<unknown, unknown, never, never>>)[key]!
      const value = decodeEncoded(field, input[key], [key], diagnostics)
      if (value !== undefined) overlay(encoded, key, value, [key], diagnostics)
      continue
    }
    diagnostics.push({
      kind: "unsupported",
      path: [key],
      message: "ignored: no setting with this name in this version",
    })
  }

  return { type: "normalized", encoded, diagnostics }
}

function normalizeSkills(input: Record<string, unknown>, encoded: Record<string, unknown>, diagnostics: Diagnostic[]) {
  if (!own(input, "skills")) return
  if (Array.isArray(input.skills)) {
    encoded.skills = decodeList(input.skills, Schema.String, ["skills"], diagnostics, decodeEncoded)
    return
  }
  if (!isRecord(input.skills)) {
    invalid(["skills"], diagnostics)
    return
  }
  encoded.skills = [
    ...decodeList(input.skills.paths, Schema.String, ["skills", "paths"], diagnostics, decodeEncoded),
    ...decodeList(input.skills.urls, Schema.String, ["skills", "urls"], diagnostics, decodeEncoded),
  ]
  // The fork kept learned skills under skills.learn; they now live in the learning block.
  if (input.skills.learn !== undefined && !own(input, "learning")) {
    encoded.learning = { skills: input.skills.learn }
  }
}

function normalizeMcp(input: Record<string, unknown>, encoded: Record<string, unknown>, diagnostics: Diagnostic[]) {
  const legacyServers: Record<string, unknown> = {}
  const nativeServers: Record<string, unknown> = {}
  const timeout: Record<string, unknown> = {}
  if (isRecord(input.experimental) && own(input.experimental, "mcp_timeout")) {
    const value = decodeEncoded(
      PositiveInt,
      input.experimental.mcp_timeout,
      ["experimental", "mcp_timeout"],
      diagnostics,
    )
    // V1 never applied this to connecting, unlike a per-server timeout.
    if (value !== undefined) {
      timeout.catalog = value
      timeout.execution = value
    }
  }
  if (own(input, "mcp")) {
    if (!isRecord(input.mcp)) invalid(["mcp"], diagnostics)
    if (isRecord(input.mcp)) {
      Object.entries(input.mcp).forEach(([name, value]) => {
        const path = ["mcp", name]
        // 0.4.2 switched a server off or on by its `enabled` flag, which a later layer may set without a command.
        if (isEnabledOnlyMcp(value)) {
          setOwn(legacyServers, name, { disabled: !(value as { enabled: boolean }).enabled })
          return
        }
        if (name === "servers" && !isDirectLegacyMcp(value)) {
          Object.entries(
            decodeMap(expandServerTimeouts(value), ConfigMCP.Server, path, diagnostics, decodeEncoded),
          ).forEach(([key, server]) => setOwn(nativeServers, key, server))
          return
        }
        if (name === "timeout" && !isDirectLegacyMcp(value)) {
          normalizeMcpTimeout(
            typeof value === "number" ? ConfigMigrateV1.migrateMcpTimeout(value) : value,
            timeout,
            path,
            diagnostics,
          )
          return
        }
        const server = decodeValue(ConfigMCPV1.Info, camelCaseLegacyOAuth(withEnvAlias(value)), path, diagnostics)
        if (server !== undefined)
          setOwn(legacyServers, name, canonical(ConfigMCP.Server, ConfigMigrateV1.migrateMcp(server)))
      })
    }
  }
  const servers = mergeMaps(legacyServers, nativeServers, ["mcp", "servers"], diagnostics)
  if (!Object.keys(servers).length && !Object.keys(timeout).length) {
    if (isRecord(input.mcp) && !Object.keys(input.mcp).length) encoded.mcp = {}
    return
  }
  encoded.mcp = {
    ...(Object.keys(timeout).length ? { timeout } : {}),
    ...(Object.keys(servers).length ? { servers } : {}),
  }
}

const LegacyOAuthKeys = new Map([
  ["client_id", "clientId"],
  ["client_secret", "clientSecret"],
  ["callback_port", "callbackPort"],
  ["redirect_uri", "redirectUri"],
])

// V1 spelled oauth keys in camelCase, and its schema drops the snake_case ones the current schema and docs use, which
// leaves a configured client ID unused. A camelCase key wins when both are given.
function camelCaseLegacyOAuth(value: unknown) {
  if (!isRecord(value) || !isRecord(value.oauth)) return value
  const oauth = value.oauth
  return {
    ...value,
    oauth: Object.fromEntries(
      Object.entries(oauth).map(([key, field]) => {
        const camel = LegacyOAuthKeys.get(key)
        return camel && !own(oauth, camel) ? [camel, field] : [key, field]
      }),
    ),
  }
}

// 0.4.2 and the fork accept `env` as a second name of `environment` on a local server. Both are kept; a key that
// both give takes the value of `environment`.
function withEnvAlias(value: unknown) {
  if (!isRecord(value) || !isRecord(value.env)) return value
  const { env, ...rest } = value
  const environment = isRecord(rest.environment) ? rest.environment : {}
  return { ...rest, environment: { ...env, ...environment } }
}

// Native servers accept the V1 bare-number timeout so one V1-shaped field does not drop the whole server.
function expandServerTimeouts(value: unknown) {
  if (!isRecord(value)) return value
  return Object.fromEntries(
    Object.entries(value).map(([name, server]) => {
      const aliased = withEnvAlias(server)
      return [
        name,
        isRecord(aliased) && typeof aliased.timeout === "number"
          ? { ...aliased, timeout: ConfigMigrateV1.migrateMcpTimeout(aliased.timeout) }
          : aliased,
      ]
    }),
  )
}

function normalizeMcpTimeout(
  value: unknown,
  timeout: Record<string, unknown>,
  path: string[],
  diagnostics: Diagnostic[],
) {
  if (!isRecord(value)) {
    invalid(path, diagnostics)
    return
  }
  const recognized = Object.entries(ConfigMCP.Timeout.fields).filter(([key]) => own(value, key))
  if (Object.keys(value).length && !recognized.length) {
    invalid(path, diagnostics)
    return
  }
  recognized.forEach(([key, field]) => {
    const leaf = decodeEncoded(field, value[key], [...path, key], diagnostics)
    if (leaf === undefined) return
    overlay(timeout, key, leaf, [...path, key], diagnostics)
  })
}

function normalizeCompaction(
  input: Record<string, unknown>,
  encoded: Record<string, unknown>,
  diagnostics: Diagnostic[],
) {
  if (!own(input, "compaction")) return
  if (!isRecord(input.compaction)) {
    invalid(["compaction"], diagnostics)
    return
  }
  unsupportedIfPresent(input.compaction, "tail_turns", ["compaction", "tail_turns"], diagnostics)
  unsupportedIfPresent(input.compaction, "prune", ["compaction", "prune"], diagnostics)
  const result: Record<string, unknown> = {}
  for (const key of ["auto", "background"] as const) {
    if (!own(input.compaction, key)) continue
    const value = decodeEncoded(
      ConfigCompaction.Info.fields[key],
      input.compaction[key],
      ["compaction", key],
      diagnostics,
    )
    if (value !== undefined) result[key] = value
  }
  const legacyTokens = own(input.compaction, "preserve_recent_tokens")
    ? decodeEncoded(
        ConfigCompaction.Keep.fields.tokens,
        input.compaction.preserve_recent_tokens,
        ["compaction", "preserve_recent_tokens"],
        diagnostics,
      )
    : undefined
  const nativeKeep = isRecord(input.compaction.keep) ? input.compaction.keep : undefined
  if (own(input.compaction, "keep") && !nativeKeep) invalid(["compaction", "keep"], diagnostics)
  const nativeTokens =
    nativeKeep && own(nativeKeep, "tokens")
      ? decodeEncoded(
          ConfigCompaction.Keep.fields.tokens,
          nativeKeep.tokens,
          ["compaction", "keep", "tokens"],
          diagnostics,
        )
      : undefined
  const tokens = prefer(legacyTokens, nativeTokens, ["compaction", "keep", "tokens"], diagnostics)
  if (tokens !== undefined) result.keep = { tokens }
  const legacyBuffer = own(input.compaction, "reserved")
    ? decodeEncoded(
        ConfigCompaction.Info.fields.buffer,
        input.compaction.reserved,
        ["compaction", "reserved"],
        diagnostics,
      )
    : undefined
  const nativeBuffer = own(input.compaction, "buffer")
    ? decodeEncoded(ConfigCompaction.Info.fields.buffer, input.compaction.buffer, ["compaction", "buffer"], diagnostics)
    : undefined
  const buffer = prefer(legacyBuffer, nativeBuffer, ["compaction", "buffer"], diagnostics)
  if (buffer !== undefined) result.buffer = buffer
  if (Object.keys(result).length || !Object.keys(input.compaction).length) encoded.compaction = result
}

// V1 provider lists and `experimental.policies` stay supported and merge into
// top-level `policies`; within a document, later sources win ties.
function normalizePolicies(
  input: Record<string, unknown>,
  encoded: Record<string, unknown>,
  diagnostics: Diagnostic[],
) {
  const generated: unknown[] = []
  const enabled = decodeProviderList(input, "enabled_providers", diagnostics)
  if (enabled.present && (!enabled.nonEmpty || enabled.values.length)) {
    generated.push({ action: "provider.use", resource: "*", effect: "deny" })
    generated.push(
      ...enabled.values.map((resource) => ({
        action: "provider.use",
        resource: ConfigMigrateV1.providerID(resource),
        effect: "allow",
      })),
    )
  }
  const disabled = decodeProviderList(input, "disabled_providers", diagnostics)
  generated.push(
    ...disabled.values.map((resource) => ({
      action: "provider.use",
      resource: ConfigMigrateV1.providerID(resource),
      effect: "deny",
    })),
  )
  const experimental = isRecord(input.experimental)
    ? decodeList(
        input.experimental.policies,
        ConfigPolicy.Info,
        ["experimental", "policies"],
        diagnostics,
        decodeEncoded,
      )
    : []
  const native = decodeList(input.policies, ConfigPolicy.Info, ["policies"], diagnostics, decodeEncoded)
  if (
    generated.length ||
    experimental.length ||
    native.length ||
    Array.isArray(input.policies) ||
    (isRecord(input.experimental) && Array.isArray(input.experimental.policies))
  )
    encoded.policies = [...generated, ...experimental, ...native]
}

function normalizeExperimental(
  input: Record<string, unknown>,
  encoded: Record<string, unknown>,
  diagnostics: Diagnostic[],
) {
  const result: Record<string, unknown> = {}
  if (own(input, "experimental")) {
    if (!isRecord(input.experimental)) invalid(["experimental"], diagnostics)
    if (isRecord(input.experimental)) {
      const experimental = input.experimental
      unsupportedExperimental.forEach((key) =>
        unsupportedIfPresent(experimental, key, ["experimental", key], diagnostics),
      )
      for (const key of ["automations", "schedules"]) {
        if (!own(experimental, key)) continue
        diagnostics.push({
          kind: "removed",
          path: ["experimental", key],
          message: "Use the top-level automations setting. Automations are enabled by default.",
        })
      }
      // `policies` merges into top-level `policies` in normalizePolicies.
      Object.entries(ConfigExperimental.Info.fields).forEach(([key, schema]) => {
        if (key === "policies" || !own(experimental, key)) return
        const value = decodeEncoded(schema, experimental[key], ["experimental", key], diagnostics)
        if (value !== undefined) result[key] = value
      })
    }
  }
  if (Object.keys(result).length || (isRecord(input.experimental) && !Object.keys(input.experimental).length))
    encoded.experimental = result
}

// 0.4.2 names with another home in this version: `web_search` is `websearch` (off unless `enabled` is true, and the
// provider defaults to Exa, as in 0.4.2); `subagent_depth` and `lsp_tool` are `experimental` settings. A setting
// written in its new place wins over the 0.4.2 name, and the conflict is reported.
function normalizeLegacyKeys(
  input: Record<string, unknown>,
  encoded: Record<string, unknown>,
  diagnostics: Diagnostic[],
) {
  if (isRecord(input.background_shell))
    unsupportedIfPresent(input.background_shell, "buffer_kb", ["background_shell", "buffer_kb"], diagnostics)
  if (own(input, "web_search")) {
    if (!isRecord(input.web_search)) {
      invalid(["web_search"], diagnostics)
    } else {
      const search = input.web_search
      const enabled = own(search, "enabled")
        ? decodeValue(Schema.Boolean, search.enabled, ["web_search", "enabled"], diagnostics)
        : false
      const provider = own(search, "provider")
        ? decodeValue(Schema.String, search.provider, ["web_search", "provider"], diagnostics)
        : undefined
      encoded.websearch = enabled === true ? { provider: provider ?? "exa" } : false
    }
  }

  const experimental: Record<string, unknown> = isRecord(encoded.experimental) ? { ...encoded.experimental } : {}
  for (const key of ["subagent_depth", "lsp_tool"] as const) {
    if (!own(input, key)) continue
    const schema = key === "lsp_tool" ? Schema.Boolean : ConfigExperimental.Info.fields.subagent_depth
    const value = decodeEncoded(schema, input[key], [key], diagnostics)
    if (value === undefined) continue
    if (own(experimental, key)) {
      if (!isDeepStrictEqual(experimental[key], value)) conflict(["experimental", key], diagnostics)
      continue
    }
    experimental[key] = value
  }
  if (Object.keys(experimental).length) encoded.experimental = experimental
}

/** 0.4.2 could drive Firefox and WebKit. The whole setting is skipped, so say why and what to set instead. */
function explainRemovedBrowserEngine(input: Record<string, unknown>, diagnostics: Diagnostic[]) {
  const engine = isRecord(input.browser) ? input.browser.engine : undefined
  if (engine !== "firefox" && engine !== "webkit") return
  diagnostics.push({
    kind: "removed",
    path: ["browser", "engine"],
    message: `browser.engine "${engine}" is no longer supported, so browser control stays off: use brave, chrome, chromium or msedge, or remove browser.engine`,
  })
}

function normalizeWatcher(input: Record<string, unknown>, encoded: Record<string, unknown>, diagnostics: Diagnostic[]) {
  if (!own(input, "watcher")) return
  if (!isRecord(input.watcher)) {
    invalid(["watcher"], diagnostics)
    return
  }
  const ignore = decodeList(input.watcher.ignore, Schema.String, ["watcher", "ignore"], diagnostics, decodeEncoded)
  encoded.watcher = ignore.length || Array.isArray(input.watcher.ignore) ? { ignore } : {}
}

const selectionKeys = {
  formatter: { info: ConfigFormatter.Info, entry: ConfigFormatter.Entry },
  lsp: { info: ConfigLSP.Info, entry: ConfigLSP.Entry },
} as const

/** A selection map may switch its domain off with a boolean, otherwise it replaces entries by name. */
function normalizeSelection(
  key: keyof typeof selectionKeys,
  input: Record<string, unknown>,
  encoded: Record<string, unknown>,
  diagnostics: Diagnostic[],
) {
  if (!own(input, key)) return
  const value = input[key]
  if (typeof value === "boolean") {
    const decoded = decodeEncoded(selectionKeys[key].info, value, [key], diagnostics)
    if (decoded !== undefined) encoded[key] = decoded
    return
  }
  const entries = decodeMap(value, selectionKeys[key].entry, [key], diagnostics, decodeEncoded)
  if (isRecord(value) && (!Object.keys(value).length || Object.keys(entries).length)) encoded[key] = entries
}

function migrateTools(value: unknown, diagnostics: Diagnostic[]) {
  if (value === undefined) return []
  if (!isRecord(value)) {
    invalid(["tools"], diagnostics)
    return []
  }
  return Object.entries(value).flatMap(([action, raw]) => {
    const enabled = decodeValue(Schema.Boolean, raw, ["tools", action], diagnostics)
    if (enabled === undefined) return []
    return [{ action: ConfigMigrateV1.normalizeAction(action), resource: "*", effect: enabled ? "allow" : "deny" }]
  })
}

// Native rules may still name the media tools by their old experimental names.
function renameTools(rules: unknown) {
  if (!Array.isArray(rules)) return rules
  return rules.map((rule) =>
    isRecord(rule) && typeof rule.action === "string"
      ? { ...rule, action: ConfigMigrateV1.renamedTool(rule.action) }
      : rule,
  )
}

function migratePermissions(value: unknown, diagnostics: Diagnostic[]) {
  if (value === undefined) return []
  if (typeof value === "string") {
    const effect = decodeValue(ConfigPermissionV1.Action, value, ["permission"], diagnostics)
    return effect === undefined ? [] : [{ action: "*", resource: "*", effect }]
  }
  if (!isRecord(value)) {
    invalid(["permission"], diagnostics)
    return []
  }
  return Object.entries(value).flatMap(([action, raw]) => {
    if (typeof raw === "string") {
      const effect = decodeValue(ConfigPermissionV1.Action, raw, ["permission", action], diagnostics)
      return effect === undefined ? [] : [{ action: ConfigMigrateV1.normalizeAction(action), resource: "*", effect }]
    }
    if (!isRecord(raw)) {
      invalid(["permission", action], diagnostics)
      return []
    }
    return Object.entries(raw).flatMap(([resource, effect], index) => {
      const decoded = decodeValue(ConfigPermissionV1.Action, effect, ["permission", action, String(index)], diagnostics)
      return decoded === undefined
        ? []
        : [{ action: ConfigMigrateV1.normalizeAction(action), resource, effect: decoded }]
    })
  })
}

function migrateProviders(value: unknown, diagnostics: Diagnostic[]) {
  if (value === undefined) return {}
  if (!isRecord(value)) {
    invalid(["provider"], diagnostics)
    return {}
  }
  const candidates = Object.entries(value).flatMap(([name, raw]) => {
    const path = ["provider", name]
    diagnoseProviderUnsupported(raw, path, diagnostics)
    if (invalidProviderOverlays(raw, path, diagnostics)) return []
    const provider = decodeValue(ConfigProviderV1.Info, raw, path, diagnostics)
    if (provider === undefined) return []
    const destination = ConfigMigrateV1.providerID(name)
    return [
      {
        name,
        destination,
        provider: canonical(ConfigProvider.Info, ConfigMigrateV1.migrateProvider(name, provider)),
      },
    ]
  })
  const current = new Set(candidates.filter((item) => item.name === item.destination).map((item) => item.destination))
  const result: Record<string, unknown> = {}
  candidates.forEach((item) => {
    if (item.name !== item.destination && current.has(item.destination)) return
    setOwn(result, item.destination, item.provider)
  })
  return result
}

function invalidProviderOverlays(value: unknown, path: string[], diagnostics: Diagnostic[]) {
  if (!isRecord(value) || !isRecord(value.options)) return false
  const headersInvalid =
    own(value.options, "headers") &&
    (!isPlainRecord(value.options.headers) ||
      Object.values(value.options.headers).some((item) => typeof item !== "string"))
  const bodyInvalid = own(value.options, "body") && !isPlainRecord(value.options.body)
  if (headersInvalid) invalid([...path, "options", "headers"], diagnostics)
  if (bodyInvalid) invalid([...path, "options", "body"], diagnostics)
  return headersInvalid || bodyInvalid
}

function diagnoseProviderUnsupported(value: unknown, path: string[], diagnostics: Diagnostic[]) {
  if (!isRecord(value)) return
  unsupportedProvider.forEach((key) => unsupportedIfPresent(value, key, [...path, key], diagnostics))
  if (!isRecord(value.models)) return
  Object.entries(value.models).forEach(([name, model]) => {
    if (!isRecord(model)) return
    unsupportedModel.forEach((key) => unsupportedIfPresent(model, key, [...path, "models", name, key], diagnostics))
    if (own(model, "status") && model.status !== "deprecated")
      unsupportedIfPresent(model, "status", [...path, "models", name, "status"], diagnostics)
    if (own(model, "interleaved") && typeof model.interleaved === "boolean")
      unsupportedIfPresent(model, "interleaved", [...path, "models", name, "interleaved"], diagnostics)
    if (isRecord(model.variants))
      Object.entries(model.variants).forEach(([variant, options]) => {
        if (isRecord(options))
          unsupportedIfPresent(
            options,
            "disabled",
            [...path, "models", name, "variants", variant, "disabled"],
            diagnostics,
          )
      })
  })
}

function diagnoseAgentUnsupported(value: unknown, path: string[], diagnostics: Diagnostic[]) {
  if (!isRecord(value)) return
  Object.entries(value).forEach(([name, agent]) => {
    if (!isRecord(agent)) return
    unsupportedIfPresent(agent, "name", [...path, name, "name"], diagnostics)
    diagnoseSelection(agent, [...path, name], diagnostics)
  })
}

// 0.4.2 agents also took Claude-style fields. The allow-list, disallowedTools and permissionMode become one ordered
// permission record (last match wins), maxTurns becomes steps and effort becomes variant, as in agent definition
// files. Hooks are read by the agent schema. Fields with no equivalent are reported and not sent to the provider.
const claudeAgentKeys = ["initialPrompt", "background", "fork", "isolation", "mcpServers"] as const

function claudeAgents(value: unknown, path: string[], diagnostics: Diagnostic[]): unknown {
  if (!isRecord(value)) return value
  return Object.fromEntries(
    Object.entries(value).map(([name, agent]) => [name, claudeAgent(agent, [...path, name], diagnostics)]),
  )
}

function claudeAgent(value: unknown, path: string[], diagnostics: Diagnostic[]): unknown {
  if (!isRecord(value)) return value
  const next: Record<string, unknown> = { ...value }
  const permission = ConfigAgentTools.permissionFromFrontmatter(value)
  if (permission !== undefined) {
    next.permission = permission
    if (typeof value.tools === "string" || Array.isArray(value.tools)) delete next.tools
    delete next.disallowedTools
  }
  delete next.permissionMode
  const mode = typeof value.permissionMode === "string" ? value.permissionMode.trim().toLowerCase() : undefined
  if (mode !== undefined && mode !== "acceptedits" && mode !== "plan" && mode !== "default")
    diagnostics.push({ kind: "unsupported", path: [...path, "permissionMode"], message: "omitted unsupported legacy agent setting" })
  if (value.maxTurns !== undefined) {
    if (next.steps === undefined) next.steps = value.maxTurns
    delete next.maxTurns
  }
  if (value.effort !== undefined) {
    if (next.variant === undefined) next.variant = value.effort
    delete next.effort
  }
  // Malformed hooks are left out alone: refusing the whole agent for them would also lose its deny rules.
  if (own(value, "hooks")) unknownHookEvents(value.hooks, ConfigHooks.AgentInfo.fields, [...path, "hooks"], diagnostics)
  if (own(value, "hooks") && Option.isNone(decodeOption(ConfigHooks.AgentInfo, value.hooks))) {
    delete next.hooks
    invalid([...path, "hooks"], diagnostics)
  }
  for (const key of claudeAgentKeys) {
    if (!own(value, key)) continue
    delete next[key]
    diagnostics.push({ kind: "unsupported", path: [...path, key], message: "omitted unsupported legacy agent setting" })
  }
  return next
}

function diagnoseSelectionMap(value: unknown, path: string[], diagnostics: Diagnostic[]) {
  if (!isRecord(value)) return
  Object.entries(value).forEach(([name, entry]) => {
    if (isRecord(entry)) diagnoseSelection(entry, [...path, name], diagnostics)
  })
}

function diagnoseSelection(value: Record<string, unknown>, path: string[], diagnostics: Diagnostic[]) {
  const modelValid = typeof value.model === "string" && ConfigMigrateV1.modelSelection(value.model) !== undefined
  if (own(value, "model") && typeof value.model === "string" && !modelValid)
    diagnostics.push({
      kind: "unsupported",
      path: [...path, "model"],
      message: "omitted unsupported legacy model reference",
    })
  if (
    own(value, "variant") &&
    typeof value.variant === "string" &&
    (!modelValid || value.variant.length === 0 || value.variant.includes("#"))
  )
    diagnostics.push({
      kind: "unsupported",
      path: [...path, "variant"],
      message: "omitted unsupported legacy model variant",
    })
}

function decodeProviderList(
  input: Record<string, unknown>,
  key: "enabled_providers" | "disabled_providers",
  diagnostics: Diagnostic[],
) {
  if (!own(input, key)) return { present: false, nonEmpty: false, values: [] as string[] }
  if (!Array.isArray(input[key])) {
    invalid([key], diagnostics)
    return { present: true, nonEmpty: true, values: [] as string[] }
  }
  return {
    present: true,
    nonEmpty: input[key].length > 0,
    values: decodeList(input[key], Schema.String, [key], diagnostics, decodeValue),
  }
}

function decodeMap<S extends Schema.Codec<unknown, unknown, never>, A>(
  value: unknown,
  schema: S,
  path: string[],
  diagnostics: Diagnostic[],
  decode: (schema: S, value: unknown, path: string[], diagnostics: Diagnostic[]) => A | undefined,
): Record<string, A> {
  if (value === undefined) return {}
  if (!isRecord(value)) {
    invalid(path, diagnostics)
    return {}
  }
  return Object.fromEntries(
    Object.entries(value).flatMap(([name, raw]): [string, A][] => {
      const decoded = decode(schema, raw, [...path, name], diagnostics)
      return decoded === undefined ? [] : [[name, decoded]]
    }),
  )
}

function decodeList<S extends Schema.Codec<unknown, unknown, never>, A>(
  value: unknown,
  schema: S,
  path: string[],
  diagnostics: Diagnostic[],
  decode: (schema: S, value: unknown, path: string[], diagnostics: Diagnostic[]) => A | undefined,
): A[] {
  if (value === undefined) return []
  if (!Array.isArray(value)) {
    invalid(path, diagnostics)
    return []
  }
  return value.flatMap((item, index) => {
    const decoded = decode(schema, item, [...path, String(index)], diagnostics)
    return decoded === undefined ? [] : [decoded]
  })
}

function decodeOption<S extends Schema.Codec<unknown, unknown, never, never>>(schema: S, value: unknown) {
  return Schema.decodeUnknownOption(schema, options)(value)
}

/** Decode and re-encode so downstream config sees the canonical shape. */
function roundTrip<S extends Schema.Codec<unknown, unknown, never, never>>(schema: S, value: unknown) {
  return decodeOption(schema, value).pipe(
    Option.flatMap((decoded) => Schema.encodeUnknownOption(schema, options)(decoded)),
  )
}

function decodeValue<S extends Schema.Codec<unknown, unknown, never, never>>(
  schema: S,
  value: unknown,
  path: string[],
  diagnostics: Diagnostic[],
) {
  const decoded = decodeOption(schema, value)
  if (Option.isSome(decoded)) return decoded.value
  invalid(path, diagnostics)
  return undefined
}

function decodeEncoded<S extends Schema.Codec<unknown, unknown, never, never>>(
  schema: S,
  value: unknown,
  path: string[],
  diagnostics: Diagnostic[],
) {
  const encoded = roundTrip(schema, value)
  if (Option.isSome(encoded)) return plain(encoded.value)
  invalid(path, diagnostics)
  return undefined
}

function canonical<S extends Schema.Codec<unknown, unknown, never, never>>(schema: S, value: unknown) {
  return plain(Option.getOrThrow(roundTrip(schema, plain(value))))
}

function plain(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(plain)
  if (!isRecord(value)) return value
  return Object.fromEntries(
    Object.entries(value).flatMap(([key, item]) => (item === undefined ? [] : [[key, plain(item)]])),
  )
}

function mergeMap(
  target: Record<string, unknown>,
  key: string,
  legacy: Readonly<Record<string, unknown>>,
  native: Readonly<Record<string, unknown>>,
  present: boolean,
  diagnostics: Diagnostic[],
) {
  const merged = mergeMaps(legacy, native, [key], diagnostics)
  if (present) target[key] = merged
}

function mergeMaps(
  legacy: Readonly<Record<string, unknown>>,
  native: Readonly<Record<string, unknown>>,
  path: string[],
  diagnostics: Diagnostic[],
) {
  const result = Object.fromEntries(Object.entries(legacy))
  Object.entries(native).forEach(([name, value]) => {
    if (own(result, name) && !isDeepStrictEqual(result[name], value)) conflict([...path, name], diagnostics)
    setOwn(result, name, value)
  })
  return result
}

function mapValues<A>(input: Readonly<Record<string, A>>, map: (value: A) => unknown) {
  return Object.fromEntries(
    Object.entries(input).flatMap(([key, value]) => {
      const mapped = map(value)
      return mapped === undefined ? [] : [[key, mapped]]
    }),
  )
}

function overlay(
  target: Record<string, unknown>,
  key: string,
  value: unknown,
  path: string[],
  diagnostics: Diagnostic[],
) {
  if (own(target, key) && !isDeepStrictEqual(target[key], value)) conflict(path, diagnostics)
  target[key] = value
}

function prefer(legacy: unknown, native: unknown, path: string[], diagnostics: Diagnostic[]) {
  if (native === undefined) return legacy
  if (legacy !== undefined && !isDeepStrictEqual(legacy, native)) conflict(path, diagnostics)
  return native
}

function unsupportedIfPresent(value: Record<string, unknown>, key: string, path: string[], diagnostics: Diagnostic[]) {
  if (!own(value, key)) return
  diagnostics.push({ kind: "unsupported", path, message: "omitted unsupported legacy setting" })
}

// Decoding drops unknown keys, so a misspelled event would leave a guarding hook silently switched off.
function unknownHookEvents(value: unknown, events: object, path: string[], diagnostics: Diagnostic[]) {
  if (!isRecord(value)) return
  for (const name of Object.keys(value)) {
    if (Object.hasOwn(events, name)) continue
    diagnostics.push({ kind: "unsupported", path: [...path, name], message: "ignored: no hook event with this name" })
  }
}

function invalid(path: string[], diagnostics: Diagnostic[]) {
  diagnostics.push({ kind: "invalid", path, message: "skipped malformed recognized value" })
}

function conflict(path: string[], diagnostics: Diagnostic[]) {
  diagnostics.push({ kind: "conflict", path, message: "retained native value over legacy value" })
}

function isDirectLegacyMcp(value: unknown) {
  return isRecord(value) && (value.type === "local" || value.type === "remote")
}

function isEnabledOnlyMcp(value: unknown) {
  return isRecord(value) && !own(value, "type") && typeof value.enabled === "boolean"
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (!isRecord(value)) return false
  const prototype = Object.getPrototypeOf(value)
  return prototype === Object.prototype || prototype === null
}

function own(value: Record<string, unknown>, key: string) {
  return Object.hasOwn(value, key)
}

function setOwn(value: Record<string, unknown>, key: string, item: unknown) {
  Object.defineProperty(value, key, { value: item, enumerable: true, configurable: true, writable: true })
}
