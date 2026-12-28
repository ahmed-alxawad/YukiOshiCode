import { expect, test } from "bun:test"
import { Effect } from "effect"
import { PermissionPolicy } from "../src/permission/policy"
import { storage } from "../src/plugin/host"
import type { KV } from "../src/kv"

// Rules saved up to 0.5.1 name YukiOshi's own tools "opencode_…". A deny that no longer matched would open them.
test("a permission rule with an old tool name still applies", () => {
  for (const action of ["opencode_session_move", "opencode_*", "yukioshi_session_move"]) {
    const policy = PermissionPolicy.fromRules([
      { action: "*", resource: "*", effect: "allow" },
      { action, resource: "*", effect: "deny" },
    ])
    expect(PermissionPolicy.isActionDenied(policy, "yukioshi_session_move")).toBe(true)
  }
})

test("a blanket allow under the old name does not grant what must be named", () => {
  const policy = PermissionPolicy.fromRules([{ action: "opencode_*", resource: "*", effect: "allow" }])
  expect(PermissionPolicy.evaluate(policy, PermissionPolicy.AUTOMATION_CHANGE, "x").effect).toBe("ask")
})

test("a renamed plugin finds what it stored before", async () => {
  const keys: string[] = []
  const kv = { get: (key: string) => Effect.sync(() => void keys.push(key)) } as unknown as KV.Interface
  await Effect.runPromise(storage(kv, "yukioshi.goal").get("state"))
  await Effect.runPromise(storage(kv, "opencode.goal").get("state"))
  expect(keys[0]).toBe(keys[1]!)
})
