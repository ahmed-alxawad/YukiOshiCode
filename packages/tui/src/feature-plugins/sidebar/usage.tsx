import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js"
import { useOptionalAgentSession } from "../../agents/context"
import { usageEntries } from "../../agents/usage-monitor"
import { usageLines, type UsageEntry } from "../../agents/usage-line"

type Colour = Plugin.Context["theme"]["text"]["base"]

/** How often the ages on the sidebar are counted again. */
const TICK_MS = 30_000

/**
 * The sidebar block of usage: one line per entry, from `usageLines`. Entries are the agents' own windows, and any
 * other block (an API cost, a plan of its own) can pass its entries here too. Empty entries show "unknown".
 */
export function UsageBlock(props: { entries: UsageEntry[]; base: Colour; muted: Colour }) {
  const [now, setNow] = createSignal(Date.now())
  onMount(() => {
    const timer = setInterval(() => setNow(Date.now()), TICK_MS)
    onCleanup(() => clearInterval(timer))
  })
  const lines = createMemo(() => usageLines(props.entries, now()))
  return (
    <box>
      <text fg={props.base}>
        <b>Usage</b>
      </text>
      <Show when={lines().length > 0} fallback={<text fg={props.muted}>unknown</text>}>
        <For each={lines()}>{(line) => <text fg={props.muted}>{line.text}</text>}</For>
      </Show>
    </box>
  )
}

/** The usage of the agents, shown while this window watches it (background agents on and the setting on). */
export function SidebarUsage(props: { context: Plugin.Context }) {
  const agents = useOptionalAgentSession()
  const entries = createMemo(() => usageEntries(agents?.usage.reports() ?? []))
  return (
    <>
      <Show when={agents?.usage.watching()}>
        <UsageBlock entries={entries()} base={props.context.theme.text.base} muted={props.context.theme.text.muted} />
      </Show>
      <Show when={!agents?.usage.watching() ? agents?.usage.unavailable() : undefined}>
        {(hint) => <UnavailableBlock hint={hint()} base={props.context.theme.text.base} muted={props.context.theme.text.muted} />}
      </Show>
    </>
  )
}

/** The sidebar block when usage cannot be watched: the title, "unavailable" and one short hint. */
export function UnavailableBlock(props: { hint: string; base: Colour; muted: Colour }) {
  return (
    <box>
      <text fg={props.base}>
        <b>Usage</b>
      </text>
      <text fg={props.muted}>unavailable</text>
      <text fg={props.muted}>{props.hint}</text>
    </box>
  )
}

export default Plugin.define({
  id: "yukioshi.sidebar.usage",
  setup(context) {
    context.ui.slot({
      append: "sidebar.content",
      render: () => <SidebarUsage context={context} />,
    })
  },
})
