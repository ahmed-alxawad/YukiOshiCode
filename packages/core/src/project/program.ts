import path from "node:path"

/** True when `candidate` is a file or folder inside `project`, or the project itself. */
export function isInside(candidate: string, project: string) {
  const relative = path.relative(path.resolve(project), path.resolve(candidate))
  const above = relative === ".." || relative.startsWith(`..${path.sep}`)
  return relative === "" || (!above && !path.isAbsolute(relative))
}

/**
 * A program that lies inside the project is the project's own code (a checkout can ship node_modules/.bin), so it
 * may run only once the project is trusted.
 */
export function mayRun(program: string, project: string, trusted: boolean) {
  return trusted || !isInside(path.resolve(program), path.resolve(project))
}
