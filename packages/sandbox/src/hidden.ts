import path from "node:path"
import type { PathRule } from "./profile"

/**
 * A writable root inside a hidden folder would be hidden with it, and the command would fail in a way nobody
 * asked for. The command is refused instead, with the reason. A hidden folder that contains a writable root is
 * fine: the hiding is applied over it.
 */
export function assertNotInside(
  rules: ReadonlyArray<PathRule>,
  hidden: ReadonlyArray<string>,
  platform: NodeJS.Platform = process.platform,
) {
  // macOS and Windows volumes ignore letter case, so `proj/.GIT` is inside `proj/.git`.
  const fold = platform === "darwin" || platform === "win32"
  const same = (value: string) => (fold ? value.toLowerCase() : value)
  for (const rule of rules) {
    for (const folder of hidden) {
      const relative = path.relative(same(folder), same(rule.path))
      const outside = relative === ".." || relative.startsWith(`..${path.sep}`) || path.isAbsolute(relative)
      if (!outside) throw new Error(`Writable folder is inside a hidden folder: ${rule.path} is inside ${folder}`)
    }
  }
}
