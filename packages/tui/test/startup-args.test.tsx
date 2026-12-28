import { expect, test } from "bun:test"
import { createAppFixture } from "./fixture/app"
import { directory, json, worktree } from "./fixture/tui-client"

const location = { directory, project: { id: "proj_test", directory: worktree, canonical: worktree } }

test("--agent and --model choose what the first screen uses", async () => {
  await using setup = await createAppFixture({
    width: 100,
    height: 30,
    args: { agent: "plan", model: "demo/second" },
    config: { animations: false, tabs: { mode: "off" } },
    fetch: async (url) => {
      if (url.pathname === "/api/agent")
        return json({
          location,
          data: ["build", "plan"].map((id) => ({
            id,
            name: id === "plan" ? "Plan" : "Build",
            mode: "primary",
            hidden: false,
            permissions: [],
          })),
        })
      if (url.pathname === "/api/provider") return json({ location, data: [{ id: "demo", name: "Demo" }] })
      if (url.pathname === "/api/model")
        return json({
          location,
          data: [
            { id: "first", providerID: "demo", name: "First Model", variants: [] },
            { id: "second", providerID: "demo", name: "Second Model", variants: [] },
          ],
        })
      return undefined
    },
  })
  await setup.ready
  const frame = await setup.waitForFrame((frame) => frame.includes("Second Model"))
  expect(frame).toContain("Plan")
  expect(frame).not.toContain("Agent not found")
})
