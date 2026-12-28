import { describe, expect, test } from "bun:test"
import { backendChecks, nestingCheck, protectionCheck } from "../../src/agents/doctor-lines"

describe("background agents doctor line", () => {
  test("ok with the embedded version", () => {
    expect(backendChecks({ file: "yukioshi-agentd", sha256: "ab", version: "2.6.7" })).toEqual([
      { name: "background agents", status: "ok", detail: "version 2.6.7" },
      expect.objectContaining({ name: "job protection", status: "ok" }),
    ])
  })

  test("skipped, not a problem, in a build without the backend", () => {
    expect(backendChecks(null)[0]?.status).toBe("skipped")
  })

  test("the job protection line says sandbox only when no container is set", () => {
    expect(protectionCheck(undefined).status).toBe("ok")
    expect(protectionCheck({ vm: { engine: "off" }, enginePath: null }).detail).toContain("sandbox only")
  })

  test("a container engine that is not installed is a problem with the next step", () => {
    const check = protectionCheck({ vm: { engine: "docker", image: "img:1" }, enginePath: null })
    expect(check.status).toBe("problem")
    expect(check.detail).toContain("install docker")
  })

  test("an installed engine is named with its image, which is not pulled", () => {
    const check = protectionCheck({ vm: { engine: "podman", image: "img:1" }, enginePath: "/usr/bin/podman" })
    expect(check.status).toBe("ok")
    expect(check.detail).toContain("podman with image img:1")
    expect(check.detail).toContain("never pulled")
  })

  test("the backend checks include the protection line", () => {
    const checks = backendChecks({ file: "yukioshi-agentd", sha256: "ab", version: "2.6.7" }, { vm: { engine: "off" }, enginePath: null })
    expect(checks.map((check) => check.name)).toEqual(["background agents", "job protection"])
  })
})

describe("nestingCheck", () => {
  test("is skipped without bwrap or when one level does not start", () => {
    expect(nestingCheck({ bwrap: false, single: false, nested: false }).status).toBe("skipped")
    expect(nestingCheck({ bwrap: true, single: false, nested: false }).status).toBe("skipped")
  })

  test("is ok when both levels work, and names the gap without failing doctor when only the nested one fails", () => {
    expect(nestingCheck({ bwrap: true, single: true, nested: true }).status).toBe("ok")
    const gap = nestingCheck({ bwrap: true, single: true, nested: false })
    expect(gap.status).toBe("ok")
    expect(gap.detail).toContain("require_agent_sandbox")
  })
})
