import type { UsageReport } from "@yukioshi/agents/types"
import { useDialog } from "../ui/dialog"
import { DialogSelect, type DialogSelectOption } from "../ui/dialog-select"
import { agentName, formatUsageSource, formatWindow } from "./format"

export function usageOptions(reports: UsageReport[], now: number): DialogSelectOption<string>[] {
  return reports.flatMap((report) => {
    const category = agentName(report.agent)
    const description = formatUsageSource(report)
    if (report.windows.length === 0) {
      return [{ title: "No quota numbers reported", value: report.agent, category, description }]
    }
    return report.windows.map((window) => ({
      title: formatWindow(window, now),
      value: `${report.agent}:${window.name}:${window.model ?? ""}`,
      category,
      description,
    }))
  })
}

export function DialogAgentUsage(props: { reports: UsageReport[] }) {
  const dialog = useDialog()
  return (
    <DialogSelect
      title="Agent usage"
      options={usageOptions(props.reports, Date.now())}
      onSelect={() => dialog.clear()}
    />
  )
}
