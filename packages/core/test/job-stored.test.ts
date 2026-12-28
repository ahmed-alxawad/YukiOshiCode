import { Database } from "bun:sqlite"
import { describe, expect, test } from "bun:test"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { JobStored } from "@yukioshi/core/job/stored"
import { SessionOwner } from "@yukioshi/core/session/owner"
import { tmpdir } from "./fixture/tmpdir"

/** A real second process: prints its identity and waits to be killed. */
async function otherOwner() {
  const module = pathToFileURL(path.join(import.meta.dir, "../src/session/owner.ts")).href
  const script = `import(${JSON.stringify(module)}).then((m) => { console.log(m.current()); setInterval(() => {}, 1000) })`
  const child = Bun.spawn([process.execPath, "-e", script], { stdout: "pipe", cwd: path.join(import.meta.dir, "..") })
  const line = await child.stdout.getReader().read()
  return {
    owner: new TextDecoder().decode(line.value).trim(),
    kill: async () => {
      child.kill("SIGKILL")
      await child.exited
    },
  }
}

function seed(file: string, owner: string) {
  const db = new Database(file)
  db.run(
    "CREATE TABLE session_v2 (id text, parent_id text, directory text, title text, time_updated integer, time_archived integer, claim_owner text)",
  )
  db.run(
    "CREATE TABLE job (id text, session_id text, kind text, title text, status text, recovery text, owner text, time_created integer)",
  )
  db.run("INSERT INTO session_v2 VALUES ('ses_root', NULL, '/work', 'root', 2, NULL, ?)", [owner])
  db.run("INSERT INTO session_v2 VALUES ('ses_child', 'ses_root', '/work', 'child', 1, NULL, NULL)")
  db.run("INSERT INTO session_v2 VALUES ('ses_other', NULL, '/elsewhere', 'other', 3, NULL, NULL)")
  const job = (id: string, session: string, shellID: string, by: string | null) =>
    db.run("INSERT INTO job VALUES (?, ?, 'shell', NULL, 'running', ?, ?, 1)", [
      id,
      session,
      JSON.stringify({ kind: "shell", shellID, command: `run ${id}` }),
      by,
    ])
  job("own", "ses_root", "sh_own", owner)
  job("daemon", "ses_child", "sh_daemon", "999999999:gone")
  job("gone", "ses_child", "sh_gone", "999999999:gone")
  job("old", "ses_root", "sh_old", null)
  db.close()
}

describe("JobStored", () => {
  test("a job is lost once its owner is killed, unless the daemon still runs it", async () => {
    await using tmp = await tmpdir()
    const file = path.join(tmp.path, "test.db")
    const child = await otherOwner()
    seed(file, child.owner)
    const statuses = async () =>
      Object.fromEntries(
        (await JobStored.tasks(file, "ses_root", new Set(["sh_daemon"]))).map((task) => [task.id, task.status]),
      )

    expect(await statuses()).toEqual({ own: "running", daemon: "running", gone: "lost", old: "unknown" })
    expect((await JobStored.sessions(file)).find((row) => row.sessionID === "ses_root")?.state).toBe("running")

    await child.kill()

    expect((await statuses()).own).toBe("lost")
    expect((await JobStored.sessions(file)).map((row) => [row.sessionID, row.directory, row.state])).toEqual([
      ["ses_other", "/elsewhere", "idle"],
      ["ses_root", "/work", "idle"],
      ["ses_child", "/work", "idle"],
    ])
  })

  test("picks the newest root session of this folder, and reads nothing from a missing database", async () => {
    await using tmp = await tmpdir()
    const file = path.join(tmp.path, "test.db")
    expect(await JobStored.sessions(file)).toEqual([])
    seed(file, SessionOwner.current())

    expect(await JobStored.latestSession(file, "/work/sub")).toBe("ses_root")
    expect(await JobStored.latestSession(file, "/working")).toBeUndefined()
  })
})
