#!/usr/bin/env bun

import { Script } from "@yukioshi/script"
import path from "path"
import { fileURLToPath } from "url"

const __filename = fileURLToPath(import.meta.url)
const __dirname = path.dirname(__filename)
const dir = path.resolve(__dirname, "..")

process.chdir(dir)

const generated = await import("./generate.ts")

await Bun.build({
  target: "node",
  entrypoints: ["./src/node.ts"],
  outdir: "./dist/node",
  format: "esm",
  sourcemap: "linked",
  external: ["jsonc-parser", "@lydell/node-pty"],
  define: {
    YUKIOSHI_MODELS_DEV: generated.modelsData,
    YUKIOSHI_VERSION: `'${Script.version}'`,
    YUKIOSHI_CHANNEL: `'${Script.channel}'`,
  },
  files: {
    "opencode-web-ui.gen.ts": "",
    "yukioshi-agentd.gen.ts": "export default null",
  },
})

console.log("Build complete")
