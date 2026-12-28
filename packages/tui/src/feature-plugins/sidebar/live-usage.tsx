/** @jsxImportSource @opentui/solid */
import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, Show } from "solid-js"
import { formatTokens, liveTotals, tokensPerSecond } from "./live-stats"

// The sidebar's context block already shows context fill, cache hit rate, and spend. This adds what it lacks.
export function SidebarLiveUsage(props: { context: Plugin.Context; sessionID: string }) {
  const theme = props.context.theme
  const session = createMemo(() => props.context.data.session.get(props.sessionID))
  const messages = createMemo(() => props.context.data.session.message.list(props.sessionID))
  const totals = createMemo(() => liveTotals(session()?.tokens))
  const speed = createMemo(() => tokensPerSecond(messages()))

  return (
    <Show when={totals().input + totals().output + totals().cacheRead > 0}>
      <box>
        <text fg={theme.text.base}>
          <b>Live</b>
        </text>
        <text fg={theme.text.muted}>
          in {formatTokens(totals().input)} · out {formatTokens(totals().output)}
        </text>
        <text fg={theme.text.muted}>cache read {formatTokens(totals().cacheRead)}</text>
        <Show when={speed() !== undefined}>
          <text fg={theme.text.muted}>{speed()} tok/s</text>
        </Show>
      </box>
    </Show>
  )
}

export default Plugin.define({
  id: "yukioshi.sidebar.live-usage",
  setup(context) {
    context.ui.slot({
      append: "sidebar.content",
      render: (props) => <SidebarLiveUsage context={context} sessionID={props.sessionID} />,
    })
  },
})
