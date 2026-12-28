import { describe, expect, test } from "bun:test"
import path from "node:path"
import { RepoMapSettings } from "../src/session/repo-map-settings"

const global = path.resolve("/tmp/yc-global-config")

const doc = (file: string, info: Record<string, unknown>) =>
  ({ type: "document", path: file, info }) as never

describe("RepoMapSettings", () => {
  test("reads repo_map from the global config only", () => {
    const settings = RepoMapSettings.settings(
      [
        doc(path.join(global, "yukioshi.json"), { repo_map: { enabled: true, tokens: 512 } }),
        doc(path.join(process.cwd(), "yukioshi.json"), { repo_map: { enabled: false, tokens: 9999 } }),
      ],
      global,
    )
    expect(settings).toEqual({ enabled: true, tokens: 512 })
  })

  test("a project file cannot switch the map on", () => {
    const settings = RepoMapSettings.settings(
      [doc(path.join(process.cwd(), "yukioshi.json"), { repo_map: { enabled: true } })],
      global,
    )
    expect(settings.enabled).toBeUndefined()
  })
})
