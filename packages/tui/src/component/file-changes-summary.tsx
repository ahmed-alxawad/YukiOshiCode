import { summarizeFileChanges, type FileChange } from "@yukioshi/core/files-changed-summary"
import { For, Show, createMemo } from "solid-js"
import { useTheme } from "../context/theme"

export function FileChangesSummary(props: { diffs: readonly FileChange[]; directory?: string }) {
  const theme = useTheme()
  const summary = createMemo(() => summarizeFileChanges(props.diffs, props.directory))

  return (
    <Show when={summary().files > 0}>
      <box marginTop={1}>
        <text fg={theme.text.muted}>
          Changed {summary().files} file{summary().files === 1 ? "" : "s"}
          <span style={{ fg: theme.diff.text.added }}>{`  +${summary().additions}`}</span>
          <span style={{ fg: theme.diff.text.removed }}>{` −${summary().deletions}`}</span>
        </text>
        <For each={summary().entries}>
          {(entry) => (
            <text>
              <span style={{ fg: theme.text.muted }}>
                {`  ${entry.path}${entry.status === "added" ? " (new)" : entry.status === "deleted" ? " (deleted)" : ""}`}
              </span>
              <Show when={entry.additions > 0}>
                <span style={{ fg: theme.diff.text.added }}>{`  +${entry.additions}`}</span>
              </Show>
              <Show when={entry.deletions > 0}>
                <span style={{ fg: theme.diff.text.removed }}>{` −${entry.deletions}`}</span>
              </Show>
            </text>
          )}
        </For>
        <Show when={summary().remaining > 0}>
          <text fg={theme.text.muted}>{`  … and ${summary().remaining} more`}</text>
        </Show>
      </box>
    </Show>
  )
}
