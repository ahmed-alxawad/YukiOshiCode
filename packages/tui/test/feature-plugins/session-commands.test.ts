import { expect, test } from "bun:test"
import type { Context } from "@yukioshi/plugin/tui/context"
import { askSideQuestion, recapSession } from "../../src/feature-plugins/prompt/btw"
import { archiveSession } from "../../src/feature-plugins/session/archive"

type Toast = { show: (input: { message: string }) => void; error: (cause: unknown) => void }

function fakes(options: { generate?: () => Promise<unknown>; update?: () => Promise<void>; confirm?: boolean; messages?: unknown[] }) {
  const generate: unknown[] = []
  const update: unknown[] = []
  const confirms: unknown[] = []
  const shown: unknown[] = []
  const messages: string[] = []
  const errors: unknown[] = []
  const context = {
    data: { session: { message: { list: () => options.messages ?? [] } } },
    client: {
      session: {
        generate: (input: unknown) => {
          generate.push(input)
          return (options.generate ?? (() => Promise.resolve({ text: "- goal: tests\n" })))()
        },
        update: (input: unknown) => {
          update.push(input)
          return (options.update ?? (() => Promise.resolve()))()
        },
      },
    },
    ui: {
      dialog: {
        show: (render: unknown) => shown.push(render),
        set: () => {},
        confirm: (input: unknown) => {
          confirms.push(input)
          return Promise.resolve(options.confirm)
        },
      },
    },
  }
  const toast: Toast = {
    show: (input) => messages.push(input.message),
    error: (cause) => errors.push(cause),
  }
  return { context: context as unknown as Pick<Context, "client" | "ui" | "data">, toast, generate, update, confirms, shown, messages, errors }
}

test("/recap sends the fixed recap prompt through the side-question path and shows the answer", async () => {
  const f = fakes({})
  const pending: number[] = []
  let count = 0
  await askSideQuestion(
    {
      context: f.context,
      toast: f.toast,
      markdown: (() => undefined) as never,
      setPending: (update) => {
        count = update(count)
        pending.push(count)
      },
    },
    "session-1",
    "/recap",
    "Recap this conversation so far in at most five short bullet points",
  )
  expect(f.generate).toHaveLength(1)
  const [input] = f.generate as [{ sessionID: string; prompt: string }]
  expect(input.sessionID).toBe("session-1")
  expect(input.prompt).toContain("Do not call any tools")
  expect(input.prompt).toContain("Recap this conversation so far")
  expect(f.shown).toHaveLength(1)
  expect(f.update).toHaveLength(0)
  expect(pending).toEqual([1, 0])
})

test("/recap on a session with no messages shows a notice and makes no model call", async () => {
  const f = fakes({ messages: [] })
  await recapSession({ context: f.context, toast: f.toast, markdown: (() => undefined) as never, setPending: () => {} }, "session-1")
  expect(f.generate).toHaveLength(0)
  expect(f.shown).toHaveLength(0)
  expect(f.messages).toEqual(["Nothing to recap yet"])
})

test("/recap on a session with messages asks the model once", async () => {
  const f = fakes({ messages: [{ id: "m1" }] })
  await recapSession({ context: f.context, toast: f.toast, markdown: (() => undefined) as never, setPending: () => {} }, "session-1")
  expect(f.generate).toHaveLength(1)
  expect(f.messages).toHaveLength(0)
})

test("a failed side question reports the error and keeps no pending state", async () => {
  const failure = new Error("offline")
  const f = fakes({ generate: () => Promise.reject(failure) })
  let count = 0
  await askSideQuestion(
    {
      context: f.context,
      toast: f.toast,
      markdown: (() => undefined) as never,
      setPending: (update) => {
        count = update(count)
      },
    },
    "session-1",
    "/recap",
    "recap",
  )
  expect(f.errors).toEqual([failure])
  expect(f.shown).toHaveLength(0)
  expect(count).toBe(0)
})

test("/archive does nothing when the confirmation is declined", async () => {
  const f = fakes({ confirm: false })
  const archived = await archiveSession({ context: f.context, toast: f.toast }, "session-1")
  expect(archived).toBe(false)
  expect(f.confirms).toHaveLength(1)
  expect(f.update).toHaveLength(0)
  expect(f.messages).toHaveLength(0)
})

test("/archive sends archived: true only after confirmation", async () => {
  const f = fakes({ confirm: true })
  const archived = await archiveSession({ context: f.context, toast: f.toast }, "session-1")
  expect(archived).toBe(true)
  expect(f.update).toEqual([{ sessionID: "session-1", archived: true }])
  expect(f.messages).toEqual(["Session archived"])
})

test("/archive reports a failed update", async () => {
  const failure = new Error("session not found")
  const f = fakes({ confirm: true, update: () => Promise.reject(failure) })
  const archived = await archiveSession({ context: f.context, toast: f.toast }, "session-1")
  expect(archived).toBe(false)
  expect(f.errors).toEqual([failure])
  expect(f.messages).toHaveLength(0)
})
