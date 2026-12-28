import type { JobCost, UsageReport } from "@yukioshi/agents/types"
import { plain } from "@yukioshi/core/background-agents/format"
import type { DialogSelectOption } from "../ui/dialog-select"
import { agentName, formatUsageSource, formatWindow } from "./format"

// The options of the usage dialog. Kept apart from the dialog component, so the list can be tested without the UI.
// Every window (5 hour, week and per model ones) with its reset time, the last read error of each agent, and the
// measured cost of a job per agent and model.
export function usageOptions(reports: UsageReport[], now: number, costs: JobCost[] = []): DialogSelectOption<string>[] {
  const rows = reports.flatMap((report) => {
    const category = agentName(report.agent)
    // Nothing was ever read: one row with the reason says it all.
    const reason = report.error ?? /^not read: (.+)$/s.exec(report.note ?? "")?.[1]
    if (report.windows.length === 0 && reason) return [{ title: sentence(plain(reason)), value: report.agent, category }]
    const description = formatUsageSource(report)
    const windows: DialogSelectOption<string>[] =
      report.windows.length === 0
        ? [{ title: "No quota numbers reported", value: report.agent, category, description }]
        : report.windows.map((window) => ({
            title: formatWindow(window, now),
            value: `${report.agent}:${window.name}:${window.model ?? ""}`,
            category,
            description,
          }))
    if (!report.error) return windows
    // The last read failed: the windows above are the older ones, and the error says why the read failed.
    return [
      ...windows,
      {
        title: `Last read failed: ${plain(report.error)}`,
        value: `error:${report.agent}`,
        category,
        description: "The windows above are the last values read before this failure.",
      },
    ]
  })
  return [...rows, ...costOptions(costs)]
}

const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1)

/** One row per agent and model: the average tokens of a job, and its share of a window when it was measured. */
export function costOptions(costs: JobCost[]): DialogSelectOption<string>[] {
  return costs.map((cost) => {
    const model = cost.model ? plain(cost.model) : "default model"
    const share =
      cost.percent_avg === null
        ? "share not measured"
        : `${cost.percent_avg.toFixed(1)}% of ${cost.window ? plain(cost.window) : "the window"} per job`
    return {
      title: `${agentName(cost.agent)} ${model}: ${cost.jobs} job${cost.jobs === 1 ? "" : "s"}, ${Math.round(cost.tokens_avg).toLocaleString("en-US")} tokens each`,
      value: `cost:${cost.agent}:${cost.model ?? ""}`,
      category: "Job cost",
      description: share,
    }
  })
}
