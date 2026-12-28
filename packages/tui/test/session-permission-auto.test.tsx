import { expect, test } from "bun:test"
import type { PermissionRequest, SessionInfo } from "@yukioshi/client"
import { createAppFixture } from "./fixture/app"
import { directory, json } from "./fixture/tui-client"

test("auto accept leaves a request that needs a person for the person", async () => {
  const session = {
    id: "ses_permission_auto",
    title: "auto",
    agent: "build",
    projectID: "proj_test",
    location: { directory },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
    time: { created: 1, updated: 1 },
  } satisfies SessionInfo
  const ordinary = {
    id: "per_ordinary",
    sessionID: session.id,
    action: "shell",
    resources: ["echo ORDINARY"],
  } satisfies PermissionRequest
  // What the server sends for a command it cannot read.
  const unreadable = {
    id: "per_unreadable",
    sessionID: session.id,
    action: "shell",
    resources: ['sh -c "$CMD"'],
    metadata: { unknown_script: true, required: true },
  } satisfies PermissionRequest
  const replies: string[] = []
  const fetched: string[] = []
  await using setup = await createAppFixture({
    width: 100,
    height: 30,
    config: { animations: false, tabs: { mode: "off" } },
    args: { sessionID: session.id, auto: true },
    fetch: (url) => {
      fetched.push(url.pathname)
      if (url.pathname === "/api/session") return json({ data: [], cursor: {} })
      if (url.pathname === `/api/session/${session.id}`) return json({ data: session })
      if (url.pathname.endsWith("/message")) return json({ data: [], cursor: {} })
      if (url.pathname.endsWith("/inbox")) return json({ data: [] })
      if (url.pathname === `/api/session/${session.id}/permission`) return json({ data: [] })
      const reply = url.pathname.match(/^\/api\/session\/[^/]+\/permission\/([^/]+)\/reply$/)
      if (reply) {
        replies.push(reply[1]!)
        return new Response(null, { status: 204 })
      }
    },
  })
  await setup.ready
  await setup.waitFor(() => fetched.includes(`/api/session/${session.id}/message`))
  await setup.flush()

  setup.events.emit({ id: "evt_unreadable", created: 1, type: "permission.asked", data: unreadable })
  await setup.waitForFrame((frame) => frame.includes('sh -c "$CMD"'))
  setup.events.emit({ id: "evt_ordinary", created: 2, type: "permission.asked", data: ordinary })
  await setup.waitFor(() => replies.includes(ordinary.id))
  await setup.flush()

  expect(replies).toEqual([ordinary.id])
  expect(setup.captureCharFrame()).toContain('sh -c "$CMD"')
}, 60000)
