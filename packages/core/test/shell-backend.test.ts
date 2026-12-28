import { describe, expect, test } from "bun:test"
import * as ShellBackend from "../src/shell-backend.js"

const ssh = {
  backend: "ssh",
  ssh: { host: "box.example", user: "dev", port: 2222, identity_file: "/home/me/my key" },
} as const

describe("shell backend plan", () => {
  const env = { PATH: "/bin", HOME: "/h", LANG: "C", OPENAI_API_KEY: "sk-secret", AWS_SECRET: "x", HTTPS_PROXY: "p" }
  const base = { command: "echo hi", cwd: "/proj/sub dir", env, root: "/proj" }

  test("docker argv: no network, project mounted, workdir mapped, env names only", () => {
    const plan = ShellBackend.plan({ backend: "docker", docker: { image: "alpine:3" } }, base)
    expect(plan.file).toBe("docker")
    const a = plan.args
    expect(a.slice(0, 3)).toEqual(["run", "--rm", "-i"])
    expect(a[a.indexOf("--network") + 1]).toBe("none")
    expect(a[a.indexOf("--mount") + 1]).toBe("type=bind,source=/proj,target=/work")
    expect(a[a.indexOf("-w") + 1]).toBe("/work/sub dir")
    expect(a.slice(-4)).toEqual(["alpine:3", "sh", "-c", "echo hi"])
    expect(a.join(" ")).not.toContain("privileged")
    expect(a.join(" ")).not.toContain("sk-secret")
    expect(a.filter((x, i) => a[i - 1] === "-e").sort()).toEqual(["HTTPS_PROXY", "LANG"])
    expect(plan.env.OPENAI_API_KEY).toBeUndefined()
    expect(plan.env.AWS_SECRET).toBeUndefined()
    expect(a[a.indexOf("--name") + 1]).toBe(plan.container!)
  })

  test("docker: cwd outside the project maps to /work, configured network is used", () => {
    const plan = ShellBackend.plan(
      { backend: "docker", docker: { image: "alpine", network: "bridge" } },
      { ...base, cwd: "/elsewhere" },
    )
    expect(plan.args[plan.args.indexOf("-w") + 1]).toBe("/work")
    expect(plan.args[plan.args.indexOf("--network") + 1]).toBe("bridge")
  })

  test("docker: option-like image, network or comma path are refused", () => {
    expect(() => ShellBackend.plan({ backend: "docker", docker: { image: "--privileged" } }, base)).toThrow()
    expect(() => ShellBackend.plan({ backend: "docker", docker: { image: "a", network: "host --x" } }, base)).toThrow()
    expect(() =>
      ShellBackend.plan({ backend: "docker", docker: { image: "a" } }, { ...base, root: "/p,readonly=false" }),
    ).toThrow()
  })

  test("ssh argv: BatchMode, connect timeout, strict host keys, key, port, one remote command after the destination", () => {
    const plan = ShellBackend.plan({ backend: "ssh", ssh: ssh.ssh }, base)
    expect(plan.file).toBe("ssh")
    expect(plan.args).toEqual([
      "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "StrictHostKeyChecking=yes", "-o", "ClearAllForwardings=yes",
      "-p", "2222", "-i", "/home/me/my key", "-o", "IdentitiesOnly=yes",
      "dev@box.example",
      expect.stringContaining("sh -c 'echo hi'"),
    ])
    expect(plan.env.OPENAI_API_KEY).toBeUndefined()
  })

  test("ssh: option-like host or user are refused", () => {
    expect(() => ShellBackend.plan({ backend: "ssh", ssh: { host: "-oProxyCommand=x" } }, base)).toThrow()
    expect(() => ShellBackend.plan({ backend: "ssh", ssh: { host: "h", user: "-x" } }, base)).toThrow()
    expect(() => ShellBackend.plan({ backend: "ssh", ssh: { host: "h", port: 70000 } }, base)).toThrow()
  })

  test("sandbox plus ssh is refused, docker and local are fine", () => {
    expect(() => ShellBackend.check({ backend: "ssh" }, true)).toThrow(/sandbox/)
    expect(() => ShellBackend.check({ backend: "ssh" }, false)).not.toThrow()
    expect(() => ShellBackend.check({ backend: "docker" }, true)).not.toThrow()
  })
})

describe("shell backend argv without executing anything", () => {
  test("ssh plan sends the remote script as exactly one argument after the destination", () => {
    for (const text of [`it's "quoted"`, "$(touch PWNED); echo '", "a\nb && c"]) {
      const plan = ShellBackend.plan({ backend: "ssh", ssh: ssh.ssh }, {
        command: `printf %s ${ShellBackend.quote(text)}`, cwd: "/p", env: {}, root: "/p",
      })
      // ssh joins the words after the destination with spaces, so the script must be the only one.
      expect(plan.args.at(-1)).toStartWith("cd '/p' 2>/dev/null || ")
      expect(plan.args.at(-1)).toEndWith(`sh -c ${ShellBackend.quote(`printf %s ${ShellBackend.quote(text)}`)}`)
    }
  })
  test("quote() wraps in single quotes and escapes embedded quotes", () => {
    expect(ShellBackend.quote("a'b")).toBe(`'a'\\''b'`)
    expect(ShellBackend.quote("$HOME `x`")).toBe("'$HOME `x`'")
  })
})

describe("shell backend from config documents", () => {
  const global = "/cfg/yukioshi"
  const remote: ShellBackend.Config = { backend: "ssh", ssh: { host: "box.example" } }

  test("only the user's own global document chooses a remote backend", () => {
    const documents: Parameters<typeof ShellBackend.fromDocuments>[0] = [
      { path: "/proj/yukioshi.jsonc", info: { shell_options: remote } },
      { info: { shell_options: { backend: "docker", docker: { image: "alpine:3" } } } },
    ]
    expect(ShellBackend.fromDocuments(documents, global)).toBeUndefined()
  })

  test("global documents are read and a later one wins", () => {
    const documents: Parameters<typeof ShellBackend.fromDocuments>[0] = [
      { path: "/cfg/yukioshi/yukioshi.jsonc", info: { shell_options: remote } },
      { path: "/cfg/yukioshi/other.jsonc", info: { shell_options: { backend: "local" } } },
    ]
    expect(ShellBackend.fromDocuments(documents, global)).toEqual({ backend: "local", ssh: { host: "box.example" } })
  })

  test("ssh with the OS sandbox is refused", () => {
    expect(() => ShellBackend.check(remote, true)).toThrow("sandbox.enabled cannot be combined")
    expect(() => ShellBackend.check(remote, false)).not.toThrow()
  })
})
