import { expect, test } from "bun:test"
import type { SessionMessageInfo } from "@yukioshi/client"
import { focusView, formatFocusView } from "../src/routes/session/focus"

const user = (id: string, text: string) => ({ id, type: "user", text }) as unknown as SessionMessageInfo
const assistant = (id: string, content: unknown[]) => ({ id, type: "assistant", content }) as unknown as SessionMessageInfo
const tool = (name: string) => ({ type: "tool", name })
const text = (value: string) => ({ type: "text", text: value })

test("focus shows only the last turn: its prompt, tools and final answer", () => {
  const view = focusView([
    user("u1", "old question"),
    assistant("a1", [tool("bash"), text("old answer")]),
    user("u2", "  fix the build  "),
    assistant("a2", [tool("read"), tool("bash"), text("first part")]),
    assistant("a3", [tool("bash"), text("Build fixed.")]),
  ])
  expect(view.prompt).toBe("fix the build")
  expect(view.tools).toEqual([
    { name: "bash", count: 2 },
    { name: "read", count: 1 },
  ])
  expect(view.answer).toBe("Build fixed.")
})

test("focus with no answer yet says so and sends nothing", () => {
  const view = focusView([user("u1", "hello"), assistant("a1", [tool("read")])])
  expect(view.answer).toBeUndefined()
  expect(formatFocusView(view)).toBe("Last prompt: hello\n\nTools: read x1\n\nFinal answer: none yet")
})

test("focus cuts long text", () => {
  const long = "x".repeat(2000)
  const out = formatFocusView(focusView([user("u1", long), assistant("a1", [text("ok")])]))
  expect(out.length).toBeLessThan(700)
  expect(out.endsWith("Final answer: ok")).toBe(true)
})
