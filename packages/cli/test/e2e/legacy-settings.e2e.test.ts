import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { cliIt } from "../lib/cli-process"
import { testProviderConfig } from "../lib/test-provider"
import { globalConfig, runtimeEnv } from "./helpers"

// A settings file as 0.4.2 wrote it, with the names the docs gave for that version. The program must start with it
// and finish a run; a name it does not know may only give a warning.
const legacy = {
  web_search: { enabled: false, provider: "exa" },
  subagent_depth: 1,
  lsp_tool: false,
  background_shell: { enabled: false },
  agent_sources: ["claude"],
  tool_search: { enabled: false },
  shell: "/bin/sh",
  autoupdate: "notify",
  redact: { enabled: true },
  memory: { enabled: false },
  mcp: { docs: { type: "local", command: ["true"], env: { DOCS_MODE: "1" } } },
}

describe("0.4.2 settings file", () => {
  cliIt.live(
    "a whole 0.4.2 settings file starts the program and a run finishes",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        globalConfig(home, { ...testProviderConfig(llm.url), ...legacy })
        yield* llm.text("done with the legacy settings")
        const result = yield* yukioshi.run("hello", {
          env: runtimeEnv(home),
        })
        yukioshi.expectExit(result, 0)
        expect(result.stderr).not.toMatch(/Invalid config|Failed to load config/)
        expect(result.stdout).toContain("done with the legacy settings")
      }),
    300_000,
  )
})
