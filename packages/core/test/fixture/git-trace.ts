import { afterAll } from "bun:test"
import fs from "fs"
import os from "os"
import path from "path"

// Windows diagnostic: git processes started by this test run write their start, exit and signal events to one file
// (git's GIT_TRACE2_EVENT format). When a file's tests end, the last events are printed, so a failing or hanging run
// shows which git call started last and whether it exited, with which status or signal.
// The targeted workflow already sets the variable: read the file git really writes to.
const file = (process.env.GIT_TRACE2_EVENT ||= path.join(os.tmpdir(), `yukioshi-git-trace-${process.pid}.jsonl`))

export function traceGit(label: string) {
  afterAll(() => {
    let events: string[]
    try {
      events = fs
        .readFileSync(file, "utf8")
        .split("\n")
        .filter((line) => /"event":"(cmd_name|exit|child_exit|signal|error)"/.test(line))
    } catch {
      return
    }
    console.error(`git trace (${label}): ${events.length} events, last ${Math.min(60, events.length)}:\n${events.slice(-60).join("\n")}`)
  })
}
