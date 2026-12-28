import { afterEach, describe, expect, test } from "bun:test"
import { spawn, withoutInherited } from "../src/pty/pty.bun"

const names = ["YUKIOSHI_PASSWORD", "PTY_TEST_LEFT_OUT"]
const before = names.map((name) => process.env[name])
afterEach(() =>
  names.forEach((name, i) => (before[i] === undefined ? delete process.env[name] : (process.env[name] = before[i]))),
)

const output = (args: string[], env: Record<string, string>) =>
  new Promise<string>((resolve) => {
    let text = ""
    const proc = spawn("/bin/sh", args, { name: "xterm-256color", cwd: "/", env })
    proc.onData((chunk) => (text += chunk))
    proc.onExit(() => setTimeout(() => resolve(text), 500))
  })

// The next two start POSIX programs (/bin/sh, /usr/bin/env) in a terminal, so they are skipped on Windows. The
// last test only checks the argument and environment lists, which are the same on every platform.
test.skipIf(process.platform === "win32")(
  "withoutInherited passes the program and its arguments on unchanged",
  async () => {
    const text = await output(["-c", 'printf "%s|" "$@"; echo "$KEPT"', "sh", "two words", 'quo"te', "$HOME"], {
      PATH: "/usr/bin:/bin",
      KEPT: "kept",
    })
    expect(text).toContain('two words|quo"te|$HOME|kept')
  },
)

test.skipIf(process.platform === "win32")(
  "a terminal does not inherit what was in the environment at the start",
  async () => {
    // A second process, because the library reads the environment a process was started with.
    const script = `import { spawn } from ${JSON.stringify(import.meta.dir + "/../src/pty/pty.bun.ts")}
    delete process.env.YUKIOSHI_PASSWORD
    const proc = spawn("/usr/bin/env", [], { name: "xterm", cwd: "/", env: { KEPT: "kept" } })
    proc.onData((chunk) => process.stdout.write(chunk))
    proc.onExit(() => setTimeout(() => process.exit(0), 500))`
    const child = Bun.spawn([process.execPath, "-e", script], {
      cwd: import.meta.dir,
      env: { ...process.env, YUKIOSHI_PASSWORD: "marker-one", PTY_TEST_LEFT_OUT: "marker-two" },
      stdout: "pipe",
    })
    const text = await new Response(child.stdout).text()
    expect(text).toContain("KEPT=kept")
    expect(text).not.toContain("marker-")
  },
)

test("a variable the caller left out is taken away, by name and without case on Windows", () => {
  process.env.PTY_TEST_LEFT_OUT = "secret"
  const options = { name: "x", cwd: "/", env: { path: "C:\\bin" } }
  const windows = withoutInherited("cmd.exe", ["/c"], options, "win32")
  expect(windows.opts.env).toMatchObject({ path: "C:\\bin", PTY_TEST_LEFT_OUT: "", YUKIOSHI_PASSWORD: "" })
  expect(Object.keys(windows.opts.env).filter((name) => name.toUpperCase() === "PATH")).toEqual(["path"])
  // The program must exist on the host that runs the test: there is no /bin/sh on Windows.
  const program = process.platform === "win32" ? process.execPath : "/bin/sh"
  const unix = withoutInherited(program, ["-c"], options, "linux")
  expect(unix.args.slice(-2)).toEqual([program, "-c"])
  expect(unix.args).toContain("PTY_TEST_LEFT_OUT")
})

describe("terminal start with a missing program", () => {
  test("is a start error, not a terminal that exits with 127", () => {
    expect(() =>
      withoutInherited("yukioshi-no-such-program", [], { env: { PATH: "/usr/bin:/bin" } } as never, "linux"),
    ).toThrow("ENOENT")
  })
})
