import { describe, expect } from "bun:test"
import { Effect, Layer, DateTime } from "effect"
import { Command } from "@yukioshi/core/command"
import { Bus } from "@yukioshi/core/bus"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { Location } from "@yukioshi/core/location"
import { Mcp } from "@yukioshi/core/mcp/index"
import { CommandPlugin } from "@yukioshi/core/plugin/command"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/schema/session"
import { SessionInbox } from "@yukioshi/schema/session-inbox"
import { SessionMessage } from "@yukioshi/schema/session-message"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { emptyMcpLayer } from "../fixture/mcp"
import { location } from "../fixture/location"
import { testEffect } from "../lib/effect"
import { host } from "./host"
import PROMPT_REVIEW from "../../src/plugin/command/review.txt"
import PROMPT_SECURITY_REVIEW from "../../src/plugin/command/security-review.txt"
import PROMPT_SIMPLIFY from "../../src/plugin/command/simplify.txt"

const directory = AbsolutePath.make("/repo/packages/app")
const project = AbsolutePath.make("/repo")
const locationLayer = Layer.succeed(
  Location.Service,
  Location.Service.of(location({ directory }, { projectDirectory: project })),
)
const it = testEffect(
  AppNodeBuilder.build(LayerNode.group([Command.node, Mcp.node, Bus.node]), [
    Mcp.node.replace(emptyMcpLayer),
    Location.node.replace(locationLayer),
  ]),
)

describe("R9 review and cleanup templates", () => {
  it.effect("registers /security-review and /simplify, and runs them with the given scope", () =>
    Effect.gen(function* () {
      const command = yield* Command.Service
      const prompts: string[] = []
      yield* CommandPlugin.Plugin.effect(
        host({
          command: {
            list: () => Effect.die("unused command.list"),
            transform: command.transform,
            reload: command.reload,
          },
          session: {
            prompt: (input) =>
              Effect.sync(() => {
                prompts.push(input.text)
                return SessionInbox.User.make({
                  id: SessionMessage.ID.make("msg_test"),
                  sessionID: input.sessionID,
                  time: { created: DateTime.makeUnsafe(0) },
                  type: "user",
                  payload: { text: input.text },
                  delivery: input.delivery ?? "steer",
                })
              }),
          },
        }),
      ).pipe(Effect.provideService(Location.Service, Location.Service.of(location({ directory }, { projectDirectory: project }))))

      expect(yield* command.get("security-review")).toMatchObject({ name: "security-review" })
      expect(yield* command.get("simplify")).toMatchObject({ name: "simplify" })
      for (const name of ["security-review", "simplify"] as const) {
        yield* command.execute({
          name,
          invocation: { sessionID: Session.ID.make("ses_test"), prompt: { text: "src/app.ts" }, delivery: "steer" },
        })
      }
      expect(prompts[0]).toContain("This is a read-only review")
      expect(prompts[0]).toContain("Input: src/app.ts")
      expect(prompts[0]).not.toContain("$ARGUMENTS")
      expect(prompts[1]).toContain("Keep behaviour the same")
      expect(prompts[1]).toContain("Input: src/app.ts")
    }),
  )

  it.effect("review template has depth words and no PR comment without the user's confirmation", () =>
    Effect.sync(() => {
      expect(PROMPT_REVIEW).toContain("## Review Depth")
      expect(PROMPT_REVIEW).toContain("`quick`")
      expect(PROMPT_REVIEW).toContain("Do not post comments on a pull request")
      expect(PROMPT_SECURITY_REVIEW).not.toMatch(/\bgit (push|commit|add|reset|checkout|stash)\b/)
      expect(PROMPT_SIMPLIFY).not.toMatch(/\bgit (push|commit|add|reset|checkout|stash)\b/)
    }),
  )
})
