// Which browser program this build runs, for the core browser control: the copy built into this program, unpacked into
// the data folder when it is needed. YUKIOSHI_BROWSER (tests and development) is read by the core itself, first.
import { Program as BrowserProgram } from "@yukioshi/core/browser-control/program"
import { Global } from "@yukioshi/util/global"
import { embeddedBrowser } from "./agent-backend/embedded"

export function browserProgram(): BrowserProgram {
  return { embedded: embeddedBrowser, dataDir: Global.Path.data }
}
