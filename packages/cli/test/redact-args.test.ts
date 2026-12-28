import { expect, test } from "bun:test"
import { redactArgs } from "../src/util/redact-args"

const log = (line: string) => redactArgs(line.split(" ")).join(" ")

test("the password is redacted in every form it can be typed", () => {
  for (const args of ["attach -p s3cret", "attach -ps3cret", "attach -p=s3cret", "run --password s3cret", "run --password=s3cret"])
    expect(log(args)).not.toContain("s3cret")
  expect(log("run -p s3cret hello")).toBe("run -p <redacted> hello")
})

test("other flags and arguments that carry secrets are redacted", () => {
  for (const args of [
    "auth login x --answer key=s3cret",
    "api post /x --data s3cret",
    "api post /x -d s3cret",
    "api get /x --header Authorization:s3cret",
    "mcp add one --env KEY=s3cret --header=Authorization=s3cret",
    "mcp add one -- server --api-key s3cret --token=s3cret",
    "run --server http://me:s3cret@host hi",
    "service set password s3cret",
    "--print-logs service set env NAME s3cret",
  ])
    expect(log(args)).not.toContain("s3cret")
})

test("ordinary arguments stay readable", () => {
  const line = "--print-logs run --model a/b --max-tokens 5 --port 3000 fix the password"
  expect(log(line)).toBe(line)
})
