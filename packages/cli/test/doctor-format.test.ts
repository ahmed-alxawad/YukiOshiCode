import { expect, test } from "bun:test"
import { formatDoctorReport } from "../src/doctor-format"

const report = {
  version: "1.0.0",
  ok: false,
  checks: [
    { name: "version", status: "ok" as const, detail: "1.0.0" },
    { name: "config", status: "problem" as const, detail: "invalid JSON", path: "/work/yukioshi.json" },
  ],
}

test("text output lists each check with its path and a verdict", () => {
  const text = formatDoctorReport(report, "text")
  expect(text).toContain("ok       version: 1.0.0")
  expect(text).toContain("problem  config: invalid JSON (/work/yukioshi.json)")
  expect(text).toContain("Some checks failed")
})

test("json output is the report itself", () => {
  expect(JSON.parse(formatDoctorReport(report, "json"))).toEqual(report)
})
