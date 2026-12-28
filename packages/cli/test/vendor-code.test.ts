import path from "node:path"
import { expect, test } from "bun:test"
import { createSolidTransformPlugin } from "@opentui/solid/bun-plugin"
import { verifyNoVendorCode } from "../script/vendor-code"

test("Anthropic's agent SDK is not in the program's module list", async () => {
  const root = path.join(import.meta.dir, "..")
  const result = await Bun.build({
    tsconfig: path.join(root, "tsconfig.json"),
    plugins: [createSolidTransformPlugin()],
    external: ["node-gyp", "@lancedb/lancedb-*", "@opentui/core-*", "@parcel/watcher-*", "@number0/iroh-*", "virtual:*"],
    format: "esm",
    splitting: true,
    target: "bun",
    metafile: true,
    entrypoints: ["index.ts", "photon-worker.ts", "claude-folder-worker.ts"].map((file) => path.join(root, "src", file)),
  })
  const inputs = result.metafile!.inputs
  // The provider itself is in, so the list is the real one.
  expect(Object.keys(inputs).some((file) => file.replaceAll("\\", "/").endsWith("claude-agent/claude/sdk.ts"))).toBe(true)
  verifyNoVendorCode(inputs)
}, 120_000)

test("the check refuses the package and its platform packages", () => {
  for (const name of ["claude-agent-sdk/sdk.mjs", "claude-agent-sdk-linux-x64/claude"]) {
    expect(() => verifyNoVendorCode({ [`../../node_modules/@anthropic-ai/${name}`]: {} })).toThrow("vendor code")
  }
  // Windows paths.
  expect(() => verifyNoVendorCode({ "..\\..\\node_modules\\@anthropic-ai\\claude-agent-sdk\\sdk.mjs": {} })).toThrow("vendor code")
  verifyNoVendorCode({ "../../node_modules/@anthropic-ai/sdk/index.mjs": {} })
})
