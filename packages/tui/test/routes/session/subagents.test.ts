import { expect, test } from "bun:test"
import { runningSubagentIDs } from "../../../src/routes/session/subagents"

test("finds the running subagents of a session, including nested ones", () => {
  const sessions = [
    { id: "main" },
    { id: "a", parentID: "main" },
    { id: "b", parentID: "main" },
    { id: "a1", parentID: "a" },
    { id: "other", parentID: "elsewhere" },
  ]
  const statuses = {
    a: { type: "busy" },
    b: { type: "idle" },
    a1: { type: "retry" },
    other: { type: "busy" },
  }

  expect(runningSubagentIDs(sessions, statuses, "main")).toEqual(["a", "a1"])
})

test("returns nothing when no subagent is running or the session has none", () => {
  const sessions = [{ id: "main" }, { id: "a", parentID: "main" }]

  expect(runningSubagentIDs(sessions, { a: { type: "idle" } }, "main")).toEqual([])
  expect(runningSubagentIDs(sessions, { a: { type: "busy" } }, "a")).toEqual([])
})

test("ends on a cycle of parent links instead of looping", () => {
  const sessions = [
    { id: "x", parentID: "y" },
    { id: "y", parentID: "x" },
  ]

  expect(runningSubagentIDs(sessions, { x: { type: "busy" }, y: { type: "busy" } }, "x")).toEqual(["y"])
})
