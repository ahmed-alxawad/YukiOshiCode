import { describe, expect, test } from "bun:test"
import { chainRefusal, needsSession, runSlashChain, slashChain } from "../src/prompt/slash-chain"

const commands = [
  { slash: { name: "raw" }, run() {} },
  { slash: { name: "color", arguments: true }, run() {} },
  { slash: { name: "config", aliases: ["settings"] }, run() {} },
]

describe("slash command chain", () => {
  test("runs known commands in the order typed", () => {
    const steps = slashChain("/raw && /color accent && /settings", commands)
    expect(steps?.map((step) => step.command.slash?.name)).toEqual(["raw", "color", "config"])
    expect(steps?.map((step) => step.input)).toEqual(["", "accent", ""])
  })

  test("a single command is not a chain", () => {
    expect(slashChain("/raw", commands)).toBeUndefined()
  })

  test("an unknown part keeps the whole text as an ordinary prompt", () => {
    expect(slashChain("/raw && /nope", commands)).toBeUndefined()
    expect(slashChain("/raw && fix the tests", commands)).toBeUndefined()
  })

  test("a command without arguments cannot take them", () => {
    expect(slashChain("/raw now && /color accent", commands)).toBeUndefined()
  })
})

describe("a chain stops instead of running on", () => {
  const ran: string[] = []
  const step = (name: string, run: () => unknown = () => ran.push(name)) => ({
    command: { slash: { name }, run },
    input: "",
  })

  test("a command that may ask or fail unseen can only be last", () => {
    expect(chainRefusal([step("compact"), step("raw")])).toBe("compact")
    expect(chainRefusal([step("raw"), step("compact")])).toBeUndefined()
  })

  test("nothing runs after a step that failed or was cancelled", async () => {
    ran.length = 0
    expect(await runSlashChain([step("color", () => false), step("raw")], () => false)).toBe(1)
    const throws = step("color", () => {
      throw new Error("cancelled")
    })
    expect(await runSlashChain([throws, step("raw")], () => false)).toBe(1)
    expect(ran).toEqual([])
  })

  test("nothing runs behind an open question", async () => {
    ran.length = 0
    let open = false
    const asks = step("todo", () => (open = true))
    expect(await runSlashChain([asks, step("raw")], () => open)).toBe(1)
    expect(ran).toEqual([])
  })
})

test("/copy without a session is not sent as a prompt", () => {
  expect(needsSession("/copy", undefined)).toBe(true)
  expect(needsSession("/copy 2", undefined)).toBe(true)
  expect(needsSession("/copy 2", "ses_1")).toBe(false)
  expect(needsSession("/copy the file to dist", undefined)).toBe(false)
})
