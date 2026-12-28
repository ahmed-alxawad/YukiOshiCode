import { expect, test } from "bun:test"
import { TextBufferRenderable, type Renderable } from "@opentui/core"
import { createAppFixture } from "./fixture/app"
import { directory, json } from "./fixture/tui-client"

const session = {
  id: "ses_autocomplete_mount",
  title: "Autocomplete",
  projectID: "proj_test",
  location: { directory },
  cost: 0,
  tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  time: { created: 0, updated: 0 },
}

async function mount() {
  const setup = await createAppFixture({
    width: 100,
    height: 30,
    config: { animations: false, tabs: { mode: "off" } },
    args: { sessionID: session.id },
    fetch: (url) => {
      if (url.pathname === "/api/session") return json({ data: [session], cursor: {} })
      if (url.pathname === `/api/session/${session.id}`) return json({ data: session })
      if (url.pathname === `/api/session/${session.id}/message`) return json({ data: [], cursor: {} })
      if (url.pathname === `/api/session/${session.id}/inbox`) return json({ data: [] })
    },
  })
  // Counts mounted text renderables, hidden or not, so the hidden popup's rows show up.
  const count = (node: Renderable, text: string): number =>
    (node instanceof TextBufferRenderable && node.plainText.includes(text) ? 1 : 0) +
    node.getChildren().reduce((total, child) => total + count(child, text), 0)
  await setup.ready
  await setup.waitForFrame((frame) => frame.includes("commands"))
  await setup.waitForVisualIdle({ quietFrames: 3 })
  return Object.assign(setup, { mounted: (text: string) => count(setup.renderer.root, text) })
}

test("the hidden autocomplete popup mounts no option rows", async () => {
  await using setup = await mount()
  expect(setup.mounted("Switch theme")).toBe(0)

  await setup.mockInput.typeText("/theme")
  await setup.waitForFrame((frame) => frame.includes("Switch theme"))
  expect(setup.mounted("Switch theme")).toBe(1)

  setup.mockInput.pressEscape()
  await setup.waitForFrame((frame) => !frame.includes("Switch theme"))
  expect(setup.mounted("Switch theme")).toBe(0)

  setup.mockInput.pressBackspace()
  await setup.waitForFrame((frame) => frame.includes("Switch theme"))
  setup.mockInput.pressEnter()
  await setup.waitForFrame((frame) => frame.includes("Themes"))
})

test("slash autocomplete lists a command once and shows the alias the search names", async () => {
  await using setup = await mount()

  await setup.mockInput.typeText("/")
  await setup.waitForFrame((frame) => frame.includes("/agents"))
  expect(setup.mounted("Switch session")).toBe(1)
  expect(setup.mounted("Exit the app")).toBe(1)

  await setup.mockInput.typeText("resu")
  await setup.waitForFrame((frame) => frame.includes("/resume") && frame.includes("Switch session"))
  expect(setup.mounted("Switch session")).toBe(1)
  expect(setup.captureCharFrame()).not.toContain("/sessions")

  setup.mockInput.pressEnter()
  await setup.waitForFrame((frame) => frame.includes("Sessions"))
})

test("/config opens the same settings menu as /settings", async () => {
  await using setup = await mount()

  await setup.mockInput.typeText("/config")
  await setup.waitForFrame((frame) => frame.includes("Open settings") && frame.includes("/config"))
  setup.mockInput.pressEnter()
  await setup.waitForFrame((frame) => frame.includes("Color mode"))
})

test("a leading percent sign opens the agent words, and a complete word closes them", async () => {
  await using setup = await mount()
  expect(setup.mounted("Show how much quota is left for each agent")).toBe(0)

  await setup.mockInput.typeText("%")
  await setup.waitForFrame((frame) => frame.includes("%claude"))
  expect(setup.mounted("%claude")).toBe(1)
  expect(setup.mounted("Show how much quota is left for each agent")).toBe(1)

  await setup.mockInput.typeText("usage")
  await setup.waitForVisualIdle({ quietFrames: 3 })
  expect(setup.mounted("Show how much quota is left for each agent")).toBe(0)
})

test("a complete agent word closes the popup, so one Enter submits it", async () => {
  await using setup = await mount()

  for (const key of "%jobs") await setup.mockInput.typeText(key)
  await setup.waitForVisualIdle({ quietFrames: 3 })
  expect(setup.mounted("List jobs and act on them")).toBe(0)

  setup.mockInput.pressEnter()
  await setup.waitForVisualIdle({ quietFrames: 3 })
  expect(setup.mounted("List jobs and act on them")).toBe(0)
  expect(setup.mounted("%jobs")).toBe(0)
}, 45000)
