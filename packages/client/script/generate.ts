import { NodeFileSystem } from "@effect/platform-node"
import { compile, emitEffectImported, emitEffectShape, emitPromise, write } from "@yukioshi/httpapi-codegen"
import {
  ClientApi,
  clientNamespace,
  deprecatedClientPaths,
  effectOmitEndpoints,
  groupNames,
  promiseOmitEndpoints,
} from "@yukioshi/protocol/client"
import { Agent } from "@yukioshi/schema/agent"
import { Artifact } from "@yukioshi/schema/artifact"
import { Automation } from "@yukioshi/schema/automation"
import { BlobStore } from "@yukioshi/schema/blob-store"
import { Command } from "@yukioshi/schema/command"
import { Config } from "@yukioshi/schema/config"
import { Credential } from "@yukioshi/schema/credential"
import { Event } from "@yukioshi/schema/event"
import { EventLog } from "@yukioshi/schema/event-log"
import { FileDiff } from "@yukioshi/schema/file-diff"
import { FileSystem } from "@yukioshi/schema/filesystem"
import { Form } from "@yukioshi/schema/form"
import { Generate } from "@yukioshi/schema/generate"
import { Instruction } from "@yukioshi/schema/instruction"
import { InstructionEntry } from "@yukioshi/schema/instruction-entry"
import { Integration } from "@yukioshi/schema/integration"
import { Job } from "@yukioshi/schema/job"
import { Location } from "@yukioshi/schema/location"
import { Mcp } from "@yukioshi/schema/mcp"
import { Model } from "@yukioshi/schema/model"
import { Money } from "@yukioshi/schema/money"
import { Permission } from "@yukioshi/schema/permission"
import { PermissionSaved } from "@yukioshi/schema/permission-saved"
import { Plugin } from "@yukioshi/schema/plugin"
import { Project } from "@yukioshi/schema/project"
import { Worktree } from "@yukioshi/schema/worktree"
import { AgentAttachment, FileAttachment, Prompt, PromptMention } from "@yukioshi/schema/prompt"
import { PromptInput } from "@yukioshi/schema/prompt-input"
import { Provider } from "@yukioshi/schema/provider"
import { Pty } from "@yukioshi/schema/pty"
import { Push } from "@yukioshi/schema/push"
import { PtyTicket } from "@yukioshi/schema/pty-ticket"
import { Question } from "@yukioshi/schema/question"
import { Reference } from "@yukioshi/schema/reference"
import { AbsolutePath, RelativePath } from "@yukioshi/schema/schema"
import { Session } from "@yukioshi/schema/session"
import { SessionAsset } from "@yukioshi/schema/session-asset"
import { SessionContextUsage } from "@yukioshi/schema/session-context-usage"
import { SessionMessage } from "@yukioshi/schema/session-message"
import { SessionInbox } from "@yukioshi/schema/session-inbox"
import { Shell } from "@yukioshi/schema/shell"
import { Skill } from "@yukioshi/schema/skill"
import { Snapshot } from "@yukioshi/schema/snapshot"
import { ApiUsage } from "@yukioshi/schema/api-usage"
import { UsageLimits } from "@yukioshi/schema/usage-limits"
import { Vcs } from "@yukioshi/schema/vcs"
import { WebSearch } from "@yukioshi/schema/websearch"
import { Workspace } from "@yukioshi/schema/workspace"
import { Effect, Schema } from "effect"
import { fileURLToPath } from "url"

const promiseContract = compile(ClientApi, {
  groupNames,
  omitEndpoints: promiseOmitEndpoints,
  namespace: clientNamespace,
  aliases: deprecatedClientPaths,
})
const effectContract = compile(ClientApi, {
  groupNames,
  omitEndpoints: effectOmitEndpoints,
  namespace: clientNamespace,
  aliases: deprecatedClientPaths,
})
const effectTypeReferences = [
  ...namespaceTypes("Agent", "@yukioshi/schema/agent", Agent),
  ...namespaceTypes("Artifact", "@yukioshi/schema/artifact", Artifact),
  ...namespaceTypes("BlobStore", "@yukioshi/schema/blob-store", BlobStore),
  ...namespaceTypes("Automation", "@yukioshi/schema/automation", Automation),
  ...namespaceTypes("Command", "@yukioshi/schema/command", Command),
  ...namespaceTypes("Config", "@yukioshi/schema/config", Config),
  ...namespaceTypes("Credential", "@yukioshi/schema/credential", Credential),
  ...namespaceTypes("Event", "@yukioshi/schema/event", Event),
  ...namespaceTypes("EventLog", "@yukioshi/schema/event-log", EventLog),
  ...namespaceTypes("FileDiff", "@yukioshi/schema/file-diff", FileDiff),
  ...namespaceTypes("FileSystem", "@yukioshi/schema/filesystem", FileSystem),
  ...namespaceTypes("Form", "@yukioshi/schema/form", Form),
  ...namespaceTypes("Generate", "@yukioshi/schema/generate", Generate),
  ...namespaceTypes("Instruction", "@yukioshi/schema/instruction", Instruction),
  ...namespaceTypes("InstructionEntry", "@yukioshi/schema/instruction-entry", InstructionEntry),
  ...namespaceTypes("Integration", "@yukioshi/schema/integration", Integration),
  ...namespaceTypes("Job", "@yukioshi/schema/job", Job),
  typeReference("Location.PublicRef", "@yukioshi/schema/location", Location.PublicRef),
  typeReference("Location.PublicInfo", "@yukioshi/schema/location", Location.PublicInfo),
  ...namespaceTypes("Mcp", "@yukioshi/schema/mcp", Mcp),
  ...namespaceTypes("Model", "@yukioshi/schema/model", Model),
  ...namespaceTypes("Money", "@yukioshi/schema/money", Money),
  ...namespaceTypes("Permission", "@yukioshi/schema/permission", Permission),
  ...namespaceTypes("PermissionSaved", "@yukioshi/schema/permission-saved", PermissionSaved),
  ...namespaceTypes("Plugin", "@yukioshi/schema/plugin", Plugin),
  ...namespaceTypes("Project", "@yukioshi/schema/project", Project),
  ...namespaceTypes("Worktree", "@yukioshi/schema/worktree", Worktree),
  ...namespaceTypes("PromptInput", "@yukioshi/schema/prompt-input", PromptInput),
  ...namespaceTypes("Provider", "@yukioshi/schema/provider", Provider),
  ...namespaceTypes("Pty", "@yukioshi/schema/pty", Pty),
  ...namespaceTypes("Push", "@yukioshi/schema/push", Push),
  ...namespaceTypes("PtyTicket", "@yukioshi/schema/pty-ticket", PtyTicket),
  ...namespaceTypes("Question", "@yukioshi/schema/question", Question),
  ...namespaceTypes("Reference", "@yukioshi/schema/reference", Reference),
  ...namespaceTypes("Session", "@yukioshi/schema/session", Session),
  ...namespaceTypes("SessionAsset", "@yukioshi/schema/session-asset", SessionAsset),
  ...namespaceTypes("SessionContextUsage", "@yukioshi/schema/session-context-usage", SessionContextUsage),
  ...namespaceTypes("SessionMessage", "@yukioshi/schema/session-message", SessionMessage),
  ...namespaceTypes("SessionInbox", "@yukioshi/schema/session-inbox", SessionInbox),
  ...namespaceTypes("Shell", "@yukioshi/schema/shell", Shell),
  ...namespaceTypes("Skill", "@yukioshi/schema/skill", Skill),
  ...namespaceTypes("Snapshot", "@yukioshi/schema/snapshot", Snapshot),
  ...namespaceTypes("ApiUsage", "@yukioshi/schema/api-usage", ApiUsage),
  ...namespaceTypes("UsageLimits", "@yukioshi/schema/usage-limits", UsageLimits),
  ...namespaceTypes("Vcs", "@yukioshi/schema/vcs", Vcs),
  ...namespaceTypes("WebSearch", "@yukioshi/schema/websearch", WebSearch),
  ...namespaceTypes("Workspace", "@yukioshi/schema/workspace", Workspace),
  typeReference("Prompt", "@yukioshi/schema/prompt", Prompt),
  typeReference("PromptMention", "@yukioshi/schema/prompt", PromptMention),
  typeReference("FileAttachment", "@yukioshi/schema/prompt", FileAttachment),
  typeReference("AgentAttachment", "@yukioshi/schema/prompt", AgentAttachment),
  typeReference("AbsolutePath", "@yukioshi/schema/schema", AbsolutePath),
  typeReference("RelativePath", "@yukioshi/schema/schema", RelativePath),
]

await Effect.runPromise(
  Effect.all(
    [
      write(
        emitPromise(promiseContract, {
          mutableOutputs: true,
        }),
        fileURLToPath(new URL("../src/promise/generated", import.meta.url)),
      ),
      write(
        emitEffectImported(effectContract, {
          module: "../../contract",
          api: "ClientApi",
          shapeModule: "../api/api.js",
        }),
        fileURLToPath(new URL("../src/effect/generated", import.meta.url)),
      ),
      write(
        emitEffectShape(effectContract, {
          typeReferences: effectTypeReferences,
          outputTypes: {
            "event.subscribe": {
              name: "OpenCodeEvent",
              import: 'import type { OpenCodeEvent } from "@yukioshi/protocol/groups/event"',
            },
          },
        }),
        fileURLToPath(new URL("../src/effect/api", import.meta.url)),
      ),
    ],
    { concurrency: 3, discard: true },
  ).pipe(Effect.provide(NodeFileSystem.layer)),
)

function namespaceTypes(namespace: string, module: string, values: object) {
  return Object.entries(values).flatMap(([name, schema]) =>
    Schema.isSchema(schema) ? [typeReference(`${namespace}.${name}`, module, schema)] : [],
  )
}

function typeReference(name: string, module: string, schema: Schema.Top) {
  return {
    schema,
    name,
    import: `import type { ${name.split(".")[0]} } from ${JSON.stringify(module)}`,
  }
}
