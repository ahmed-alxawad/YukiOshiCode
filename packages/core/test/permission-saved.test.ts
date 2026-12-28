import { describe, expect, test } from "bun:test"
import { Global } from "@yukioshi/util/global"
import { PermissionSaved } from "@yukioshi/core/permission/saved"

describe("PermissionSaved.narrow", () => {
  test.each([
    ["shell", "*"],
    ["shell", "* *"],
    ["shell", "bash *"],
    ["shell", "/bin/bash *"],
    ["shell", "python3 *"],
    ["shell", "sh -c *"],
    ["shell", "sudo *"],
    ["shell", "yukioshi *"],
    ["external_directory", "*"],
    ["external_directory", "/*"],
    ["external_directory", "/"],
    ["external_directory", "~/*"],
    ["external_directory", "C:\\*"],
    ["external_directory", `${Global.Path.home}/*`],
  ])("refuses the broad %s save %s", (action, pattern) => {
    expect(PermissionSaved.narrow(action, [pattern])).toEqual([])
  })

  test.each([
    ["shell", "git status *"],
    ["shell", "npm test *"],
    ["shell", "sudo rm *"],
    ["shell", "bash -c npm"],
    ["shell", "time *"],
    ["external_directory", "/srv/project/*"],
    ["edit", "*"],
    ["webfetch", "*"],
    ["read", "*"],
    ["mcp_tool", "*"],
  ])("keeps the normal save %s %s", (action, pattern) => {
    expect(PermissionSaved.narrow(action, [pattern])).toEqual([pattern])
  })

  test("drops only the broad patterns of a save list", () => {
    expect(PermissionSaved.narrow("shell", ["git status *", "bash *", "npm test *"])).toEqual([
      "git status *",
      "npm test *",
    ])
  })
})

describe("PermissionSaved.narrow wrappers and interpreters", () => {
  test.each([
    ["shell", "xargs *"],
    ["shell", "nohup bash *"],
    ["shell", "nohup *"],
    ["shell", "timeout 5 bash *"],
    ["shell", "timeout 5 *"],
    ["shell", "nice bash *"],
    ["shell", "sudo bash *"],
    ["shell", "env FOO=1 bash *"],
    ["shell", "xargs -n 1 sh *"],
    ["shell", "python3.12 *"],
    ["shell", "bun *"],
    ["shell", "cmd /c *"],
    ["shell", "cmd.exe /C *"],
  ])("refuses the broad save %s %s", (action, pattern) => {
    expect(PermissionSaved.narrow(action, [pattern])).toEqual([])
  })

  test.each([
    ["shell", "time *"],
    ["shell", "nice *"],
    ["shell", "time rm *"],
    ["shell", "timeout 5 rm *"],
    ["shell", "xargs rm *"],
    ["shell", "python3 script.py *"],
    ["shell", "bun test *"],
    ["shell", "git status *"],
  ])("keeps the normal save %s %s", (action, pattern) => {
    expect(PermissionSaved.narrow(action, [pattern])).toEqual([pattern])
  })
})
