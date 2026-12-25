import { expect, test } from "bun:test"
import { recentAnswers } from "../../../src/routes/session/recent-answers"

const message = (id: string, role: "user" | "assistant") => ({ id, role })

test("lists the newest answer first, joining its text parts", () => {
  const messages = [message("u1", "user"), message("a1", "assistant"), message("u2", "user"), message("a2", "assistant")]
  const parts = {
    a1: [{ type: "text", text: "first" }],
    a2: [
      { type: "text", text: " second " },
      { type: "tool" },
      { type: "text", text: "part" },
    ],
  }

  expect(recentAnswers(messages, parts, 10)).toEqual([
    { messageID: "a2", text: "second \npart" },
    { messageID: "a1", text: "first" },
  ])
})

test("skips assistant messages that have no text", () => {
  const messages = [message("a1", "assistant"), message("a2", "assistant")]
  const parts = { a1: [{ type: "text", text: "kept" }], a2: [{ type: "tool" }] }

  expect(recentAnswers(messages, parts, 10)).toEqual([{ messageID: "a1", text: "kept" }])
})

test("keeps only the limit", () => {
  const messages = [message("a1", "assistant"), message("a2", "assistant"), message("a3", "assistant")]
  const parts = {
    a1: [{ type: "text", text: "one" }],
    a2: [{ type: "text", text: "two" }],
    a3: [{ type: "text", text: "three" }],
  }

  expect(recentAnswers(messages, parts, 2).map((item) => item.text)).toEqual(["three", "two"])
})

test("returns nothing when there are no answers", () => {
  expect(recentAnswers([message("u1", "user")], { u1: [{ type: "text", text: "hi" }] }, 10)).toEqual([])
})
