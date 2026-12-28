// Files that hold sign-in tokens are hidden from sandboxed commands, unless the user allows one.
import { afterAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { prepare } from "../src/backend"
import { run } from "../src/context"
import { hiddenReads, sandboxHint, shellProfile } from "../src/policy"

const base = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "yk-cred-")))
const home = path.join(base, "home")
const project = path.join(base, "project")
mkdirSync(project, { recursive: true })
afterAll(() => rmSync(base, { recursive: true, force: true }))

function put(file: string, content = "secret-value") {
  const target = path.join(home, file)
  mkdirSync(path.dirname(target), { recursive: true })
  writeFileSync(target, content)
  return target
}

const files = [
  ".git-credentials",
  ".config/git/credentials",
  ".config/gh/hosts.yml",
  ".docker/config.json",
  ".kube/config",
  ".pypirc",
]
files.forEach((file) => put(file))
// A dotfile manager keeps the file elsewhere and links to it.
put("dotfiles/netrc")
symlinkSync("dotfiles/netrc", path.join(home, ".netrc"))

const npmrc = (content: string) => {
  const file = put(".npmrc", content)
  return hiddenReads(home, undefined).includes(file)
}

function cat(file: string, readable: string[] = []) {
  const profile = shellProfile({
    project: [project],
    writable: [],
    protected: [],
    temporary: path.join(base, "tmp"),
    home,
    readable,
    network: "allow",
  })
  return Effect.runPromise(
    run(
      profile,
      Effect.gen(function* () {
        const launch = yield* prepare({
          command: `cat '${path.join(home, file)}'`,
          args: [],
          cwd: project,
          shell: "/bin/sh",
          environment: { PATH: process.env.PATH },
        })
        return spawnSync(launch.command, [...launch.args], { cwd: project, encoding: "utf8" }).stdout
      }).pipe(Effect.scoped),
    ),
  )
}

describe("sign-in files", () => {
  test.skipIf(process.platform === "win32")("cannot be read by a sandboxed command", async () => {
    for (const file of [...files, ".netrc"]) expect([file, await cat(file)]).toEqual([file, ""])
  })

  test.skipIf(process.platform === "win32")("can be read when the user allows the file", async () => {
    expect(await cat(".netrc", [path.join(home, ".netrc")])).toBe("secret-value")
    expect(await cat(".pypirc", [path.join(home, ".netrc")])).toBe("")
  })

  test("sign-in files that a variable moved elsewhere are hidden too", () => {
    const moved = {
      XDG_CONFIG_HOME: path.join(home, "cfg"),
      GH_CONFIG_DIR: path.join(home, "gh"),
      DOCKER_CONFIG: path.join(home, "docker"),
      KUBECONFIG: [path.join(home, "kube-a"), path.join(home, "kube-b")].join(path.delimiter),
      NPM_CONFIG_USERCONFIG: path.join(home, "npm-settings"),
      AWS_SHARED_CREDENTIALS_FILE: path.join(home, "aws-keys"),
      GNUPGHOME: path.join(home, "keys"),
    }
    const expected = [
      put("cfg/git/credentials"),
      put("cfg/gh/hosts.yml"),
      put("gh/hosts.yml"),
      put("docker/config.json"),
      put("kube-a"),
      put("kube-b"),
      put("npm-settings", "//registry.example.invalid/:_authToken=abc"),
      put("aws-keys"),
      path.dirname(put("keys/private.key")),
    ]
    const hidden = hiddenReads(home, undefined, process.platform, [], moved)
    expect(expected.filter((file) => !hidden.includes(file))).toEqual([])
    expect(hiddenReads(home, undefined, process.platform, [expected[4]!], moved)).not.toContain(expected[4])
    put("npm-settings", "save-exact=true")
    expect(hiddenReads(home, undefined, process.platform, [], moved)).not.toContain(expected[6])
    // A variable without a full path names no file that can be hidden, and an empty one names none.
    expect(hiddenReads(home, undefined, process.platform, [], { KUBECONFIG: "", GNUPGHOME: "keys" })).toEqual(
      hiddenReads(home, undefined),
    )
  })

  // The Windows sandbox cannot hide files, so its profile lists none to hide (policy.ts).
  test.skipIf(process.platform === "win32")("the variables of the running program count when none are given", () => {
    const before = process.env.KUBECONFIG
    process.env.KUBECONFIG = put("kube-running")
    try {
      const profile = shellProfile({
        project: [project],
        writable: [],
        protected: [],
        temporary: path.join(base, "tmp"),
        home,
        network: "allow",
      })
      expect(profile.filesystem.denyRead).toContain(path.join(home, "kube-running"))
    } finally {
      if (before === undefined) delete process.env.KUBECONFIG
      else process.env.KUBECONFIG = before
    }
  })

  test(".npmrc is hidden only when it holds a token or password", () => {
    expect(npmrc("registry=https://example.invalid/\nsave-exact=true\n")).toBe(false)
    expect(npmrc("//registry.example.invalid/:_authToken=${NPM_TOKEN}\n")).toBe(false)
    expect(npmrc("; _authToken=old\n# _password=old\n")).toBe(false)
    expect(npmrc("//registry.example.invalid/:_authToken=abc\n")).toBe(true)
    expect(npmrc("_auth = dXNlcjpwYXNz\n")).toBe(true)
    expect(npmrc('//r.example.invalid/:_password="cGFzcw=="\n')).toBe(true)
  })

  test.each([
    "fatal: could not read Username for 'https://example.invalid': terminal prompts disabled",
    "npm error code E401",
    "npm error code ENEEDAUTH",
    "To get started with GitHub CLI, please run:  gh auth login",
    "error loading config file \"/home/u/.kube/config\": open /home/u/.kube/config: permission denied",
    "unauthorized: authentication required",
  ])("a failure that looks like a missing sign-in names the hidden files: %s", (output) => {
    expect(sandboxHint(output, 1, "linux")).toContain("sign-in files")
    expect(sandboxHint(output, 0, "linux")).toBeUndefined()
  })
})
