/** @jsxImportSource @opentui/solid */
import type { ApiSummary } from "@yukioshi/core/api-usage"
import { Plugin } from "@yukioshi/plugin/tui"
import { createSignal, For, onCleanup, onMount } from "solid-js"
import { useClient } from "../../context/client"
import { useData } from "../../context/data"
import { useLocation } from "../../context/location"
import { apiUsageLines } from "./api-line"

/** How often the API spend is read again while the sidebar is open. */
const MINUTE_MS = 60_000

/**
 * API spend of YukiOshi's own sessions, read from the server. The first read waits for the first screen; after that it
 * is read again when a step ends and once a minute. Nothing is read per message delta, and nothing is shown until a
 * read has answered.
 */
export function SidebarApiUsage(props: { context: Plugin.Context }) {
  const theme = props.context.theme
  const client = useClient()
  const data = useData()
  const location = useLocation()
  const [summary, setSummary] = createSignal<ApiSummary | undefined>(undefined)
  const load = () => {
    const ref = location.ref ?? data.location.default()
    void client.api.experimental.usage
      .api({ location: ref })
      .then((value) => setSummary(value.data))
      .catch(() => undefined)
  }
  onMount(() => {
    const first = setTimeout(load, 0)
    const minute = setInterval(load, MINUTE_MS)
    const stepEnded = props.context.data.on("session.step.ended", load)
    onCleanup(() => {
      clearTimeout(first)
      clearInterval(minute)
      stepEnded()
    })
  })
  return <For each={apiUsageLines(summary())}>{(line) => <text fg={theme.text.muted}>{line}</text>}</For>
}

export default Plugin.define({
  id: "opencode.sidebar.api-usage",
  setup(context) {
    context.ui.slot({
      append: "sidebar.content",
      render: () => <SidebarApiUsage context={context} />,
    })
  },
})
