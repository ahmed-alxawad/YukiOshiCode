export * as ConfigAgentDefinition from "./agent-definition.js"

import { ConfigAgent } from "@yukioshi/schema/config/agent"
import { ConfigHooks } from "@yukioshi/schema/config/hooks"
import { Result, SchemaIssue, SchemaParser } from "effect"
import { ConfigAgentV1 } from "../v1/config/agent.js"
import { ConfigMigrateV1 } from "../v1/config/migrate.js"
import { ConfigMarkdown } from "./markdown.js"
import { ConfigAgentTools } from "./agent-tools.js"

// One agent definition, whatever its source (markdown file, Claude agent file, --agents JSON), turned into the
// agent schema. Shared by config loading and `agent validate`, so both report the same reason for a rejection.

const decodeAgent = SchemaParser.decodeUnknownResult(ConfigAgent.Info)
const decodeLegacyAgent = SchemaParser.decodeUnknownResult(ConfigAgentV1.Info)
const formatIssue = SchemaIssue.makeFormatterDefault()
const agentKeys = new Set(["name", "variant", ...Object.keys(ConfigAgent.Info.fields)])
/**
 * Every frontmatter name an agent file may use and the loader reads, from the current and legacy schemas and the
 * Claude-style mappings above. `agent validate` reports every other name as not carried over.
 */
export const FIELDS: ReadonlySet<string> = new Set([
  ...agentKeys,
  ...ConfigAgentV1.KNOWN_KEYS,
  ...ConfigAgentTools.FIELDS,
])
// Fields only V2 understands. A definition that uses any of them is read as V2, whatever else it contains.
const nativeKeys = ["permissions", "request", "system", "disabled"]

export type Outcome =
  | {
      readonly _tag: "Agent"
      readonly agent: ConfigAgent.Info
      /** Things that were dropped or changed, for a warning. */
      readonly notes: readonly string[]
    }
  | { readonly _tag: "Rejected"; readonly reason: string }

export function fromFields(input: {
  readonly name: string
  readonly data: Record<string, unknown>
  readonly body: string
  /** A file from a `.claude` folder: Claude's frontmatter, with the mappings below. */
  readonly claude?: boolean
}): Outcome {
  const notes: string[] = []
  let data = input.data
  // Claude-style fields for every source: the allow-list, disallowedTools and permissionMode become one ordered
  // permission record (last match wins), maxTurns becomes steps. An unknown tool name never widens anything.
  const permission = ConfigAgentTools.permissionFromFrontmatter(data)
  if (permission !== undefined || data.maxTurns !== undefined) {
    data = { ...data }
    if (permission !== undefined) {
      data.permission = permission
      if (typeof data.tools === "string" || Array.isArray(data.tools)) delete data.tools
      delete data.disallowedTools
      delete data.permissionMode
    }
    if (data.maxTurns !== undefined) {
      if (data.steps === undefined) data.steps = data.maxTurns
      delete data.maxTurns
    }
  }
  if (typeof data.model === "string" && ConfigAgentTools.INHERIT_MODELS.has(data.model.trim().toLowerCase())) {
    const model = String(data.model)
    data = { ...data }
    delete data.model
    if (model.trim().toLowerCase() !== "inherit")
      notes.push(`model "${model}" is a Claude alias; the agent inherits the parent model instead`)
  }
  if (input.claude) {
    if (typeof data.permissionMode === "string" && data.permissionMode.trim().toLowerCase() === "bypasspermissions")
      notes.push('permissionMode "bypassPermissions" is not supported and was ignored')
    // Claude's hooks run with its own permission model; an agent file from a .claude folder does not add hooks here.
    if (data.hooks !== undefined) {
      data = { ...data }
      delete data.hooks
      notes.push("hooks in a Claude agent file are ignored")
    }
  }
  const events = data.hooks
  if (typeof events === "object" && events !== null) {
    // Decoding drops unknown keys, so say which hooks will never run.
    const unknown = Object.keys(events).filter((key) => !Object.hasOwn(ConfigHooks.AgentInfo.fields, key))
    if (unknown.length > 0) notes.push(`ignored unknown hook events: ${unknown.join(", ")}`)
  }
  const keys = Object.keys(data)
  const unsupported = keys.filter((key) => !agentKeys.has(key))
  const legacy = unsupported.length > 0 && !keys.some((key) => nativeKeys.includes(key))
  if (!legacy && unsupported.length > 0) notes.push(`ignored unsupported agent fields: ${unsupported.join(", ")}`)
  // Native definitions join a legacy model + variant without sending request/permissions through migration.
  const decoded = legacy
    ? Result.map(
        decodeLegacyAgent({ name: input.name, ...data, prompt: input.body }, { errors: "all" }),
        ConfigMigrateV1.migrateAgent,
      )
    : decodeAgent({ ...ConfigMarkdown.joinLegacyVariant(data), system: input.body }, { errors: "all" })
  if (Result.isFailure(decoded)) return { _tag: "Rejected", reason: formatIssue(decoded.failure) }
  // Native rules may still name the media tools by their old experimental names.
  const permissions = decoded.success.permissions?.map((rule) => ({
    ...rule,
    action: ConfigMigrateV1.renamedTool(rule.action),
  }))
  const agent = permissions ? ConfigAgent.Info.make({ ...decoded.success, permissions }) : decoded.success
  return { _tag: "Agent", agent, notes }
}
