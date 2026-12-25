// A second YukiOshi as windows-real.test.ts needs one: runs a command in its own project, then
// ends, or with "stay" waits to be killed.
import path from "node:path"
import { sandboxed } from "./windows-sandboxed"

const [root, mode] = process.argv.slice(2)
const result = await sandboxed(path.join(root!, "project"), root!, "cmd.exe", "echo x> made")
if (result.exitCode !== 0) throw new Error(result.stderr.toString())
console.log("ran")
if (mode === "stay") await Bun.sleep(10 * 60_000)
