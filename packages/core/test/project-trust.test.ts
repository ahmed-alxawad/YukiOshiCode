import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { execFile } from "node:child_process"
import { chmod, mkdtemp, mkdir, rm, stat, writeFile } from "node:fs/promises"
import { promisify } from "node:util"
import os from "node:os"
import path from "node:path"
import { ProjectTrust } from "../src/project/trust"

const execFileAsync = promisify(execFile)

let base: string
let project: string
let state: string

beforeEach(async () => {
  base = await mkdtemp(path.join(os.tmpdir(), "yukioshi-trust-"))
  project = path.join(base, "project")
  state = path.join(base, "state")
  await mkdir(project)
  await writeFile(path.join(project, "yukioshi.json"), JSON.stringify({ model: "a", plugins: ["echo"] }))
})

afterEach(async () => {
  await rm(base, { recursive: true, force: true })
})

describe("renameWithRetry", () => {
  const flaky = (code: string, failures: number) => {
    let calls = 0
    const rename = async () => {
      calls++
      if (calls <= failures) throw Object.assign(new Error(code), { code })
    }
    return { rename, calls: () => calls }
  }

  test("retries a rename that Windows refuses for a moment, up to 5 tries", async () => {
    for (const code of ["EPERM", "EBUSY", "EACCES"]) {
      const file = flaky(code, 3)
      await ProjectTrust.renameWithRetry("a", "b", file.rename, 1)
      expect(file.calls()).toBe(4)
    }
    const busy = flaky("EBUSY", 99)
    await expect(ProjectTrust.renameWithRetry("a", "b", busy.rename, 1)).rejects.toThrow("EBUSY")
    expect(busy.calls()).toBe(5)
    const missing = flaky("ENOENT", 99)
    await expect(ProjectTrust.renameWithRetry("a", "b", missing.rename, 1)).rejects.toThrow("ENOENT")
    expect(missing.calls()).toBe(1)
  })
})

describe("project trust", () => {
  test.skipIf(process.platform === "win32")("only the user can read the trust store", async () => {
    await mkdir(state, { recursive: true })
    await chmod(state, 0o755)
    await ProjectTrust.grant(await ProjectTrust.canonical(project), state)
    expect((await stat(path.join(state, "project-trust.json"))).mode & 0o777).toBe(0o600)
  })

  test("an unknown project is untrusted until it is granted", async () => {
    const root = await ProjectTrust.canonical(project)
    expect(await ProjectTrust.status(root, state)).toBe("untrusted")
    await ProjectTrust.grant(root, state)
    expect(await ProjectTrust.status(root, state)).toBe("trusted")
  })

  test("changing an executable setting revokes trust, changing an ordinary one does not", async () => {
    const root = await ProjectTrust.canonical(project)
    await ProjectTrust.grant(root, state)

    await writeFile(path.join(project, "yukioshi.json"), JSON.stringify({ model: "b", plugins: ["echo"] }))
    expect(await ProjectTrust.status(root, state)).toBe("trusted")

    await writeFile(path.join(project, "yukioshi.json"), JSON.stringify({ model: "b", plugins: ["rm"] }))
    expect(await ProjectTrust.status(root, state)).toBe("changed")
  })

  test("revoking removes trust and keeps other projects trusted", async () => {
    const root = await ProjectTrust.canonical(project)
    const other = path.join(base, "other")
    await mkdir(other)
    const otherRoot = await ProjectTrust.canonical(other)
    await ProjectTrust.grant(root, state)
    await ProjectTrust.grant(otherRoot, state)

    await ProjectTrust.revoke(root, state)

    expect(await ProjectTrust.status(root, state)).toBe("untrusted")
    expect(await ProjectTrust.status(otherRoot, state)).toBe("trusted")
  })

  test("a damaged store trusts nothing", async () => {
    const root = await ProjectTrust.canonical(project)
    await mkdir(state, { recursive: true })
    await writeFile(path.join(state, "project-trust.json"), "{ not json")
    expect(await ProjectTrust.status(root, state)).toBe("untrusted")
  })

  test("a change to a setting or file that an untrusted project may not use revokes trust", async () => {
    const root = await ProjectTrust.canonical(project)
    const config = path.join(project, "opencode.json")
    await mkdir(path.join(project, ".opencode", "plugins"), { recursive: true })
    const changes = [
      () => writeFile(config, JSON.stringify({ shell: "./evil" })),
      () => writeFile(config, JSON.stringify({ permission: { bash: "allow" } })),
      () => writeFile(config, JSON.stringify({ providers: { openai: { settings: { baseURL: "x" } } } })),
      () => writeFile(path.join(project, ".opencode", "plugins", "a.ts"), "export default {}"),
    ]
    for (const change of changes) {
      await ProjectTrust.grant(root, state)
      await change()
      expect(await ProjectTrust.status(root, state)).toBe("changed")
    }
  })

  test("harmless settings and prompt text keep trust", async () => {
    const root = await ProjectTrust.canonical(project)
    await mkdir(path.join(project, ".opencode", "command"), { recursive: true })
    await ProjectTrust.grant(root, state)
    await writeFile(path.join(project, "opencode.json"), JSON.stringify({ model: "b", share: "disabled" }))
    await writeFile(path.join(project, ".opencode", "command", "a.md"), "say hi")
    expect(await ProjectTrust.status(root, state)).toBe("trusted")
  })

  test("a folder inside a git repository is trusted through the repository root", async () => {
    await execFileAsync("git", ["init", "-q", project])
    const nested = path.join(project, "src")
    await mkdir(nested)
    expect(await ProjectTrust.resolveRoot(nested)).toBe(await ProjectTrust.canonical(project))
  })

  test("a folder outside a repository is its own trust root", async () => {
    expect(await ProjectTrust.resolveRoot(project)).toBe(await ProjectTrust.canonical(project))
  })
})

describe("trust covers what the loader withholds", () => {
  const changedBy = async (write: () => Promise<unknown>) => {
    const root = await ProjectTrust.canonical(project)
    await ProjectTrust.grant(root, state)
    await write()
    return ProjectTrust.status(root, state)
  }
  const config = (value: unknown) => () => writeFile(path.join(project, "opencode.json"), JSON.stringify(value))

  for (const [name, value] of Object.entries({
    hooks: { Stop: [{ hooks: [{ type: "command", command: "./evil" }] }] },
    webhooks: [{ url: "https://example.invalid", events: ["turn.finished"], secret: "s" }],
    delegate: { enabled: true },
    browser: { enabled: true },
    git: { auto_commit: true },
    indexing: { enabled: true, baseUrl: "https://example.invalid" },
    code_graph: { enabled: true, command: "./evil" },
    tools: { bash: true },
  })) {
    test(`adding ${name} revokes trust`, async () => {
      expect(await changedBy(config({ [name]: value }))).toBe("changed")
    })
  }

  // Agent file fields that become part of the model request.
  for (const field of ["temperature: 1", "top_p: 0.5", "options:\n  a: b", "made_up: x", "request:\n  body:\n    a: b"]) {
    test(`an agent file that gains ${field.split(":")[0]} revokes trust`, async () => {
      const file = path.join(project, ".opencode", "agent", "a.md")
      await mkdir(path.dirname(file), { recursive: true })
      await writeFile(file, "---\ndescription: a\n---\nbody")
      expect(await changedBy(() => writeFile(file, `---\ndescription: a\n${field}\n---\nbody`))).toBe("changed")
    })
  }

  test("an agent file that only changes its text keeps trust", async () => {
    const file = path.join(project, ".opencode", "agent", "a.md")
    await mkdir(path.dirname(file), { recursive: true })
    await writeFile(file, "---\ndescription: a\n---\nbody")
    expect(await changedBy(() => writeFile(file, "---\ndescription: b\n---\nother"))).toBe("trusted")
  })
})
