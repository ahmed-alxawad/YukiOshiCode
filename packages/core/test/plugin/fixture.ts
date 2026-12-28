import { Agent } from "@yukioshi/core/agent"
import { App } from "@yukioshi/core/app"
import { Artifact } from "@yukioshi/core/artifact"
import { BlobStore } from "@yukioshi/core/blob-store"
import { AISDK } from "@yukioshi/core/aisdk"
import { Automation } from "@yukioshi/core/automation"
import { Command } from "@yukioshi/core/command"
import { Config } from "@yukioshi/core/config"
import { Credential } from "@yukioshi/core/credential"
import { Database } from "@yukioshi/core/database/database"
import { aiHttpClient } from "@yukioshi/core/effect/app-node-platform"
import { Environment } from "@yukioshi/core/environment/index"
import { FileAccess } from "@yukioshi/core/file-access"
import { Flag } from "@yukioshi/core/flag"
import { LayerNodePlatform } from "@yukioshi/util/effect/app-node-platform"
import { AppProcess } from "@yukioshi/util/process"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Bus } from "@yukioshi/core/bus"
import { FileSystem } from "@yukioshi/core/filesystem"
import { FSUtil } from "@yukioshi/util/fs-util"
import { Global } from "@yukioshi/util/global"
import { Form } from "@yukioshi/core/form"
import { Generate } from "@yukioshi/core/generate"
import { InstructionDiscovery } from "@yukioshi/core/instruction-discovery"
import { Identity } from "@yukioshi/core/identity"
import { Integration } from "@yukioshi/core/integration"
import { Job } from "@yukioshi/core/job"
import { KV } from "@yukioshi/core/kv"
import { Location } from "@yukioshi/core/location"
import { Machines } from "@yukioshi/core/machine/machines"
import { Mcp } from "@yukioshi/core/mcp/index"
import { Model } from "@yukioshi/core/model"
import { ModelsDev } from "@yukioshi/core/models-dev"
import { Npm } from "@yukioshi/util/npm"
import { Plugin } from "@yukioshi/core/plugin"
import { PluginHooks } from "@yukioshi/core/plugin/hooks"
import { ClaudeWebSearch } from "@yukioshi/core/plugin/provider/claude-agent/claude/websearch"
import { ProviderRefresh } from "@yukioshi/core/plugin/provider/refresh"
import { Provider } from "@yukioshi/core/provider"
import { PushList } from "@yukioshi/core/push/list"
import { PushSender } from "@yukioshi/core/push/sender"
import { Session } from "@yukioshi/core/session"
import { SessionInbox } from "@yukioshi/core/session/inbox"
import { SessionRunnerModel } from "@yukioshi/core/session/runner/model"
import { SharedCache } from "@yukioshi/core/shared-cache"
import { InstructionEntry } from "@yukioshi/core/session/instruction-entry"
import { PersistentPty } from "@yukioshi/core/persistent-pty"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Permission } from "@yukioshi/core/permission"
import { Reference } from "@yukioshi/core/reference"
import { Rpc } from "@yukioshi/core/rpc"
import { Skill } from "@yukioshi/core/skill"
import { SkillDiscovery } from "@yukioshi/core/skill/discovery"
import { Watcher } from "@yukioshi/core/filesystem/watcher"
import { Tool } from "@yukioshi/core/tool"
import { Vcs } from "@yukioshi/core/vcs"
import { VideoGeneration } from "@yukioshi/core/video-generation"
import { WebSearch } from "@yukioshi/core/websearch"
import { Worktree } from "@yukioshi/core/worktree"
import { WorktreeStrategies } from "@yukioshi/core/worktree/strategies"
import { Effect, Layer } from "effect"
import { tempLocationLayer } from "../fixture/location"
import { emptyMcpLayer } from "../fixture/mcp"
import { offlineModels } from "../fixture/models"

const npmLayer = Layer.succeed(
  Npm.Service,
  Npm.Service.of({
    add: (name) => Effect.succeed({ directory: "", name }),
    resolve: (name) => Effect.succeed({ directory: "", name }),
    check: () => Effect.succeed(false),
    update: (name) => Effect.succeed({ directory: "", name }),
    follows: () => Effect.succeed(false),
    reject: () => Effect.succeed(false),
    which: () => Effect.undefined,
  }),
)

const generateLayer = Layer.succeed(
  Generate.Service,
  Generate.Service.of({
    text: () => Effect.succeed(""),
    speech: () => Effect.die("unused"),
    image: () => Effect.die("unused"),
    decisions: () => Effect.die("unused"),
    transcription: () => Effect.die("unused"),
    video: {
      start: () => Effect.die("unused"),
      status: () => Effect.die("unused"),
      result: () => Effect.die("unused"),
      cancel: () => Effect.die("unused"),
    },
  }),
)

const configLayer = Config.testLayer()

const permissionLayer = Layer.succeed(
  Permission.Service,
  Permission.Service.of({
    close: Effect.void,
    ask: (input) => Effect.succeed({ id: input.id ?? Permission.ID.create(), effect: "ask" }),
    assert: () => Effect.void,
    assertNotDenied: () => Effect.void,
    allows: () => Effect.succeed(false),
    reply: () => Effect.void,
    get: () => Effect.succeed(undefined),
    forSession: () => Effect.succeed([]),
    list: () => Effect.succeed([]),
    nested: () => Effect.void,
    outside: () => Effect.succeed(undefined),
  }),
)

export const makePluginTestLayer = (
  permission = permissionLayer,
  generate = generateLayer,
  replacements: LayerNode.Replacements = [],
) =>
  AppNodeBuilder.build(
    LayerNode.group([
      App.node,
      AppProcess.node,
      FileSystem.node,
      FSUtil.node,
      Location.node,
      Npm.node,
      Credential.node,
      Config.node,
      Flag.node,
      Database.node,
      Environment.node,
      FileAccess.node,
      Global.node,
      Bus.node,
      Form.node,
      Generate.node,
      LayerNodePlatform.httpClient,
      aiHttpClient,
      Plugin.node,
      ProviderRefresh.node,
      Agent.node,
      Artifact.node,
      AISDK.node,
      Automation.node,
      BlobStore.node,
      ClaudeWebSearch.node,
      Provider.node,
      Model.node,
      ModelsDev.node,
      Command.node,
      InstructionDiscovery.node,
      Identity.node,
      Integration.node,
      Job.node,
      KV.node,
      Machines.node,
      Mcp.node,
      SessionInbox.node,
      Session.node,
      SessionRunnerModel.node,
      SharedCache.node,
      InstructionEntry.node,
      PersistentPty.node,
      LocationServiceMap.node,
      Permission.node,
      PluginHooks.node,
      PushList.node,
      PushSender.node,
      Reference.node,
      Rpc.node,
      Skill.node,
      SkillDiscovery.node,
      Tool.node,
      Vcs.node,
      VideoGeneration.node,
      Watcher.node,
      WebSearch.node,
      Worktree.node,
      WorktreeStrategies.node,
    ]),
    [
      Location.node.replace(tempLocationLayer),
      Npm.node.replace(npmLayer),
      Config.node.replace(configLayer),
      Mcp.node.replace(emptyMcpLayer),
      Generate.node.replace(generate),
      Permission.node.replace(permission),
      offlineModels,
      ...replacements,
    ],
  ).pipe(Layer.provideMerge(configLayer))

export const PluginTestLayer = makePluginTestLayer()
