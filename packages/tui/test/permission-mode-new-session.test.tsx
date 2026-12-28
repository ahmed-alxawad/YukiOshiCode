import { expect, test } from "bun:test"
import { createAppFixture } from "./fixture/app"
import { json } from "./fixture/tui-client"

const location = {
  directory: "/tmp/yukioshi/packages/tui",
  project: { id: "project", directory: "/tmp/yukioshi", canonical: "/tmp/yukioshi" },
}

test("a permission mode chosen before the first message is stored once the session exists", async () => {
  const calls: string[] = []
  let session: { id: string } | undefined
  await using setup = await createAppFixture({
    fetch: async (url, request) => {
      if (url.pathname === "/api/agent")
        return json({ location, data: [{ id: "build", mode: "primary", hidden: false, permissions: [] }] })
      if (url.pathname === "/api/provider") return json({ location, data: [{ id: "demo", name: "Demo" }] })
      if (url.pathname === "/api/model")
        return json({ location, data: [{ id: "model", providerID: "demo", name: "Demo Model", variants: [] }] })
      if (url.pathname === "/api/session" && request.method === "POST") {
        const record: { id: string } = await request.json()
        session = record
        calls.push("create")
        return json({
          data: {
            ...record,
            location: { directory: location.directory },
            projectID: "project",
            cost: 0,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            time: { created: 0, updated: 0 },
          },
        })
      }
      if (/^\/api\/session\/[^/]+\/permission\/mode$/.test(url.pathname)) {
        // As the real server answers for a session it does not have.
        if (!session) return json({ message: "not found" }, { status: 404 })
        calls.push(`mode ${((await request.json()) as { mode: string }).mode}`)
        return new Response(null, { status: 204 })
      }
      if (/^\/api\/session\/[^/]+\/prompt$/.test(url.pathname)) {
        calls.push("prompt")
        return json({ data: {} })
      }
      if (/^\/api\/session\/[^/]+\/(message|inbox|permission)$/.test(url.pathname))
        return json({ data: [], cursor: {} })
      if (/^\/api\/session\/[^/]+\/(agent|model)$/.test(url.pathname)) return new Response(null, { status: 204 })
      return undefined
    },
  })

  await setup.ready
  await setup.waitForFrame((frame) => frame.includes("Demo Model"))
  setup.mockInput.pressKey("p", { ctrl: true })
  await setup.waitForFrame((frame) => frame.includes("Search"))
  await setup.mockInput.typeText("cycle permission")
  await setup.waitForFrame((frame) => frame.includes("Cycle permission mode"))
  setup.mockInput.pressEnter()
  await setup.waitForFrame((frame) => frame.includes("Build auto ·"))
  await setup.mockInput.typeText("hello")
  setup.mockInput.pressEnter()
  await setup.waitFor(() => calls.includes("prompt"))
  expect(calls).toEqual(["create", "mode auto", "prompt"])
})
