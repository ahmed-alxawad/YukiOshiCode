// One-line API spend for the sidebar, from the summary of `core/api-usage`. Pure.

import { formatUsd, type ApiSummary, type Bucket } from "@yukioshi/core/api-usage"

/** `API today $0.84 estimate`: a catalog estimate is marked, a reported cost is not, and an unknown price reads `unknown`. */
export function apiCostLine(label: string, bucket: Bucket) {
  const estimate = bucket.cost !== null && bucket.costSource === "estimate" ? " estimate" : ""
  return `API ${label} ${formatUsd(bucket.cost)}${estimate}`
}

/** `API today $0.84`, plus the week and month when they have usage. */
export function apiUsageLines(summary: ApiSummary | undefined): string[] {
  if (!summary) return []
  const lines = [apiCostLine("today", summary.today)]
  if (summary.week.rows > 0) lines.push(apiCostLine("week", summary.week))
  if (summary.month.rows > 0) lines.push(apiCostLine("month", summary.month))
  return lines
}
