// TODO: Keep additional network capabilities inside Schema and Protocol as the client grows; /effect must never import
// Core or Server. Preserve these datatype exports so internal model reorganizations do not require caller migrations.
import type { Effect } from "effect"
import type { OpenCode } from "./client.js"

export * from "./generated/index"
export { OpenCode } from "./client.js"
export type {
  AgentApi,
  AppApi,
  CommandApi,
  ConfigApi,
  EventApi,
  IntegrationApi,
  ModelApi,
  PluginApi,
  ProviderApi,
  ReferenceApi,
  RpcApi,
  RpcClient,
  WebSearchApi,
  SessionApi,
  SkillApi,
} from "./api.js"
export { Agent } from "@yukioshi/schema/agent"
export { Command } from "@yukioshi/schema/command"
export { Config } from "@yukioshi/schema/config"
export { Credential } from "@yukioshi/schema/credential"
export { Event } from "@yukioshi/schema/event"
export { EventLog } from "@yukioshi/schema/event-log"
export { FileSystem } from "@yukioshi/schema/filesystem"
export { Form } from "@yukioshi/schema/form"
export { Integration } from "@yukioshi/schema/integration"
export { Location } from "@yukioshi/schema/location"
export { Model } from "@yukioshi/schema/model"
export { Permission } from "@yukioshi/schema/permission"
export { PermissionSaved } from "@yukioshi/schema/permission-saved"
export { Project } from "@yukioshi/schema/project"
export { Worktree } from "@yukioshi/schema/worktree"
export { Vcs } from "@yukioshi/schema/vcs"
export { Provider } from "@yukioshi/schema/provider"
export { Pty } from "@yukioshi/schema/pty"
export { Question } from "@yukioshi/schema/question"
export { Reference } from "@yukioshi/schema/reference"
export { WebSearch } from "@yukioshi/schema/websearch"
export { AbsolutePath, RelativePath } from "@yukioshi/schema/schema"
export { Session } from "@yukioshi/schema/session"
export { SessionInbox } from "@yukioshi/schema/session-inbox"
export { SessionMessage } from "@yukioshi/schema/session-message"
export { Skill } from "@yukioshi/schema/skill"
export { Prompt } from "@yukioshi/schema/prompt"
export { PromptInput } from "@yukioshi/schema/prompt-input"
export type { OpenCodeEvent } from "@yukioshi/protocol/groups/event"
export type OpenCodeClient = Effect.Success<ReturnType<typeof OpenCode.make>>
