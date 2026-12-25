// Files that every release must leave out, even inside packages that are kept. Their OAuth clients
// were given to OpenCode alone, so YukiOshi cannot ship them. Used by import.mjs for both trees of a merge,
// so a later release does not bring them back as a change.
import fs from "node:fs"
import path from "node:path"

export function dropExcluded(dir, excluded) {
  for (const file of Object.keys(excluded)) fs.rmSync(path.join(dir, file), { force: true })
}
