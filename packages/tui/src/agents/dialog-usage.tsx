import type { JobCost, UsageReport } from "@yukioshi/agents/types"
import { useDialog } from "../ui/dialog"
import { DialogSelect } from "../ui/dialog-select"
import { usageOptions } from "./usage-options"

export function DialogAgentUsage(props: { reports: UsageReport[]; costs?: JobCost[] }) {
  const dialog = useDialog()
  return (
    <DialogSelect
      title="Agent usage"
      options={usageOptions(props.reports, Date.now(), props.costs ?? [])}
      onSelect={() => dialog.clear()}
    />
  )
}
