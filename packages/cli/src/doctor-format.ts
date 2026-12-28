import type { DoctorReport } from "./doctor"

// Plain text for people, one check per line; JSON for scripts. Both carry the same checks.
export function formatDoctorReport(report: DoctorReport, format: "text" | "json"): string {
  if (format === "json") return JSON.stringify(report, null, 2) + "\n"
  const lines = report.checks.map((check) => {
    const where = check.path ? ` (${check.path})` : ""
    return `${check.status.padEnd(8)} ${check.name}: ${check.detail}${where}`
  })
  const verdict = report.ok ? "All checks passed." : "Some checks failed. Fix the lines marked problem."
  return [...lines, "", verdict].join("\n") + "\n"
}
