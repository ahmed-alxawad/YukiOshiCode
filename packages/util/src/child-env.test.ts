import { describe, expect, test } from "bun:test"
import { childEnvironment } from "./child-env.js"

const host = {
  PATH: "/usr/bin",
  HTTPS_PROXY: "http://proxy.example",
  GITHUB_TOKEN_FOR_TOOLS: "user-owned",
  YUKIOSHI_PASSWORD: "lease",
  YUKIOSHI_SERVER_PASSWORD: "login",
  YUKIOSHI_AUTH_CONTENT: '{"openai":{"key":"x"}}',
  YUKIOSHI_API_KEY: "google",
  YUKIOSHI_TERMINAL: "1",
}

describe("childEnvironment", () => {
  test("drops YukiOshi's own passwords and sign-ins and keeps the user's variables", () => {
    const env = childEnvironment({ platform: "linux", parent: host })
    expect(env).toEqual({
      PATH: "/usr/bin",
      HTTPS_PROXY: "http://proxy.example",
      GITHUB_TOKEN_FOR_TOOLS: "user-owned",
      YUKIOSHI_TERMINAL: "1",
    })
  })

  test("drops the names listed in YUKIOSHI_SHELL_HIDE_ENV from the host and from the call", () => {
    const env = childEnvironment({
      platform: "linux",
      parent: { ...host, YUKIOSHI_SHELL_HIDE_ENV: "AWS_SECRET, GITHUB_TOKEN_FOR_TOOLS" },
      extra: { YUKIOSHI_SHELL_HIDE_ENV: "HTTPS_PROXY" },
    })
    expect(env.GITHUB_TOKEN_FOR_TOOLS).toBeUndefined()
    expect(env.HTTPS_PROXY).toBeUndefined()
    expect(env.PATH).toBe("/usr/bin")
  })

  test("the caller's own variables are added last and may name a variable the host hides", () => {
    const env = childEnvironment({ platform: "linux", parent: host, extra: { PATH: "/opt/tools", FORMATTER_MODE: "fast" } })
    expect(env.PATH).toBe("/opt/tools")
    expect(env.FORMATTER_MODE).toBe("fast")
    expect(env.YUKIOSHI_PASSWORD).toBeUndefined()
  })

  test("keeps a named sign-in only when the caller asks for it", () => {
    const env = childEnvironment({ platform: "linux", parent: host, keep: ["YUKIOSHI_AUTH_CONTENT"] })
    expect(env.YUKIOSHI_AUTH_CONTENT).toBe('{"openai":{"key":"x"}}')
    expect(env.YUKIOSHI_PASSWORD).toBeUndefined()
  })

  test("skips variables without a value", () => {
    const env = childEnvironment({ platform: "linux", parent: { PATH: "/usr/bin", EMPTY: undefined } })
    expect(env).toEqual({ PATH: "/usr/bin" })
  })

  test("reads this process's environment when no parent is given", () => {
    process.env.YUKIOSHI_PASSWORD = "from-test"
    try {
      expect(childEnvironment().YUKIOSHI_PASSWORD).toBeUndefined()
    } finally {
      delete process.env.YUKIOSHI_PASSWORD
    }
  })

  test("on Windows a variable differing only in case replaces the host's, so exactly one remains", () => {
    const env = childEnvironment({
      parent: { Path: "C:\\Windows", SystemRoot: "C:\\WINDOWS" },
      extra: { PATH: "C:\\tools" },
      platform: "win32",
    })
    const paths = Object.keys(env).filter((name) => name.toUpperCase() === "PATH")
    expect(paths).toEqual(["PATH"])
    expect(env.PATH).toBe("C:\\tools")
    expect(env.SystemRoot).toBe("C:\\WINDOWS")
  })

  test("on Windows the own secrets and the hide list match names in any case", () => {
    const env = childEnvironment({
      parent: {
        PATHEXT: ".EXE",
        yukioshi_password: "lease",
        Yukioshi_Api_Key: "google",
        Aws_Secret: "hidden",
        HTTPS_PROXY: "http://proxy.example",
      },
      extra: { YUKIOSHI_SHELL_HIDE_ENV: "aws_secret" },
      platform: "win32",
    })
    expect(env).toEqual({ PATHEXT: ".EXE", HTTPS_PROXY: "http://proxy.example", YUKIOSHI_SHELL_HIDE_ENV: "aws_secret" })
  })

  test("on Windows a kept sign-in is kept whatever the case it was given in", () => {
    const env = childEnvironment({
      parent: { yukioshi_auth_content: "{}" },
      keep: ["YUKIOSHI_AUTH_CONTENT"],
      platform: "win32",
    })
    expect(env.yukioshi_auth_content).toBe("{}")
  })

  test("elsewhere names stay case-sensitive, so Path and PATH are both kept", () => {
    const env = childEnvironment({ parent: { Path: "/a", PATH: "/b" }, platform: "linux" })
    expect(env).toEqual({ Path: "/a", PATH: "/b" })
  })
})

describe("childEnvironment ssh askpass", () => {
  test("drops the token the askpass helper answers with", () => {
    const env = childEnvironment({ platform: "linux", parent: { PATH: "/usr/bin", YUKIOSHI_SSH_ASKPASS_TOKEN: "t0k" } })
    expect(env).toEqual({ PATH: "/usr/bin" })
  })
})

test("Windows programs always get PATHEXT, and a set one stays", () => {
  expect(childEnvironment({ parent: { Path: "C:\\bin" }, platform: "win32" }).PATHEXT).toBe(".COM;.EXE;.BAT;.CMD")
  expect(childEnvironment({ parent: { PathExt: ".EXE;.PY" }, platform: "win32" })).toEqual({ PathExt: ".EXE;.PY" })
  expect(childEnvironment({ parent: { PATH: "/bin" }, platform: "linux" })).toEqual({ PATH: "/bin" })
})
