import { describe, expect } from "bun:test"
import { Effect } from "effect"
import fs from "node:fs"
import path from "node:path"
import { cliIt } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { testProviderConfig } from "../lib/test-provider"
import { globalConfig, requestToolResults, runtimeEnv } from "./helpers"

// The stand-in shell is a script, which Windows cannot start as a shell.
describe.skipIf(process.platform === "win32")("the configured shell", () => {
  for (const from of ["content", "global file"] as const)
    cliIt.live(
      from === "global file"
        ? "of the user's global settings runs the model's commands and the hooks"
        : "named by inline settings is not used in an untrusted folder",
      ({ home, llm, opencode }) =>
        Effect.gen(function* () {
          const stand = path.join(home, "stand-in-sh")
          const used = path.join(home, "stand-in-used")
          fs.writeFileSync(stand, `#!/bin/sh\necho "$@" >> "${used}"\nexec /bin/sh "$@"\n`, { mode: 0o755 })
          if (from === "global file") globalConfig(home, { shell: stand })
          globalConfig(home, { hooks: { userPromptSubmit: [{ command: "printf from-hook" }] } })
          yield* llm.push(reply().tool("bash", { command: "echo from-tool", description: "say" }))
          yield* llm.text("done")
          const config = { ...testProviderConfig(llm.url), ...(from === "content" ? { shell: stand } : {}) }
          const result = yield* opencode.run("say something", {
            cwd: home,
            env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: JSON.stringify(config) },
          })
          opencode.expectExit(result, 0)
          expect(requestToolResults((yield* llm.inputs).at(-1)!).join()).toContain("from-tool")
          const calls = fs.existsSync(used) ? fs.readFileSync(used, "utf8") : ""
          if (from === "content") return expect(calls).toBe("")
          expect(calls).toContain("echo from-tool")
          expect(calls).toContain("printf from-hook")
        }),
      120_000,
    )
})
