import { Plugin } from "@yukioshi/plugin/tui"
import { createMemo, createSignal, Match, Show, Switch } from "solid-js"
import { contextUsage, formatContextUsage } from "../../util/session"
import { useTerminalDimensions } from "../../util/terminal-dimensions"
import { TextAttributes } from "@opentui/core"
import { useInteractivity } from "../../context/interactivity"
import { stringWidth } from "../../util/string-width"
import { createGoal, GoalStatus } from "./goal"
import { busyCounts, busyTab } from "../../routes/session/composer/tabs"
import { useConfig } from "../../config"
import { useLocal } from "../../context/local"
import { useUsageLimits } from "../../component/usage"
import { formatDollars } from "../../util/usage-limits"

const money = new Intl.NumberFormat("en-US", {
  style: "currency",
  currency: "USD",
})

export type PromptFooterParts = { context?: boolean; cost?: boolean }

/** The parts the user switched on or off in `prompt.footer`; a missing key keeps the part on. */
export function promptFooterParts(input?: PromptFooterParts) {
  return { context: input?.context !== false, cost: input?.cost !== false }
}

export function PromptFooter(props: {
  context: Plugin.Context
  sessionID?: string
  mode: "normal" | "shell"
  showDetails: boolean
  hints?: boolean
  parts?: PromptFooterParts
  /** The workspace usage left for the selected model, already formatted; undefined hides it. */
  quota?: string
}) {
  const dimensions = useTerminalDimensions()
  const [liveHovered, setLiveHovered] = createSignal(false)
  const counts = createMemo(() =>
    props.sessionID
      ? busyCounts({ data: props.context.data, sessionID: props.sessionID, location: props.context.location })
      : { scripts: 0, images: 0, videos: 0, subagents: 0, shells: 0 },
  )
  const scripts = createMemo(() => label(counts().scripts, "script"))
  const images = createMemo(() => label(counts().images, "image"))
  const videos = createMemo(() => label(counts().videos, "video"))
  const subagents = createMemo(() => label(counts().subagents, "subagent"))
  const shells = createMemo(() => label(counts().shells, "shell"))
  const status = createMemo(() => {
    if (!props.sessionID) return { core: [] as string[], extras: [] as string[] }
    const session = props.context.data.session.get(props.sessionID)
    if (!session) return { core: [] as string[], extras: [] as string[] }
    const usage = contextUsage(
      props.context.data.session.message.list(props.sessionID),
      props.context.data.location.model.list(session.location),
      session.revert?.messageID,
    )
    const totalCost = props.context.data.session.cost(props.sessionID)
    const subagentCost = session.parentID ? 0 : Math.max(0, totalCost - (session.cost ?? 0))
    const parts = promptFooterParts(props.parts)
    const core = [
      parts.context && usage ? formatContextUsage(usage.tokens, usage.percent) : undefined,
      parts.cost && totalCost > 0 ? money.format(totalCost) : undefined,
      props.quota,
    ].filter((item): item is string => Boolean(item))
    const extras = [
      parts.context && usage?.cacheHitPercent !== undefined && !usage.coldStart
        ? `${usage.cacheHitPercent}% cache`
        : undefined,
      parts.cost && subagentCost > 0 ? `${money.format(subagentCost)} sub` : undefined,
    ].filter((item): item is string => Boolean(item))
    return { core, extras }
  })
  const live = createMemo(() =>
    [scripts(), images(), videos(), subagents(), shells()].filter((item): item is string => Boolean(item)),
  )
  const goal = createGoal(props.context, () => props.sessionID)
  // Prompt hints read as disabled while the session does not own input, e.g. while a side panel is focused.
  const interactive = useInteractivity()
  const shortcut = (id: string) => props.context.keymap.shortcuts(id)[0]
  const layout = createMemo(() => {
    const hints = props.hints !== false
    const command = hints ? shortcut("command.palette.show") : undefined
    const items = status()
    if (items.core.length === 0 && items.extras.length === 0)
      return { usage: [] as string[], shortcuts: hints && dimensions().width >= 44 }
    return promptFooterLayout({
      width: Math.max(0, dimensions().width - 8),
      core: items.core,
      extras: items.extras,
      shortcuts: command ? [`${command} commands`] : [],
    })
  })

  return (
    <Switch>
      <Match when={props.mode === "normal"}>
        <Switch>
          <Match when={goal() || live().length > 0 || status().core.length > 0 || status().extras.length > 0}>
            <box flexDirection="row" flexShrink={props.showDetails && layout().usage.length > 0 ? 0 : 1} minWidth={0}>
              <Show when={live().length > 0}>
                <box
                  flexShrink={0}
                  onMouseOver={() => setLiveHovered(true)}
                  onMouseOut={() => setLiveHovered(false)}
                  onMouseUp={() => props.context.keymap.dispatch("session.child.first", busyTab(counts()))}
                >
                  <text
                    fg={liveHovered() ? props.context.theme.text.base : props.context.theme.text.muted}
                    wrapMode="none"
                  >
                    <Show when={shortcut("session.child.first")}>
                      {(value) => <span style={{ fg: props.context.theme.text.base }}>{value()} </span>}
                    </Show>
                    {live().join(" · ")}
                  </text>
                </box>
              </Show>
              <Show when={props.sessionID && goal()}>
                <Show when={live().length > 0}>
                  <text fg={props.context.theme.text.muted} wrapMode="none" flexShrink={0}>
                    {" · "}
                  </text>
                </Show>
                <GoalStatus context={props.context} sessionID={props.sessionID ?? ""} goal={goal} />
              </Show>
              <Show when={props.showDetails && layout().usage.length > 0}>
                <text fg={props.context.theme.text.muted} wrapMode="none" flexShrink={0}>
                  <Show when={live().length > 0 || goal()}> · </Show>
                  {layout().usage.join(" · ")}
                </text>
              </Show>
            </box>
          </Match>
          <Match when={props.showDetails && layout().shortcuts}>
            <text
              fg={interactive() ? props.context.theme.text.base : props.context.theme.text.action.primary.disabled}
              attributes={interactive() ? 0 : TextAttributes.DIM}
              flexShrink={0}
            >
              {shortcut("agent.cycle")}{" "}
              <span style={interactive() ? { fg: props.context.theme.text.muted } : {}}>agents</span>
            </text>
          </Match>
        </Switch>
        <Show when={props.showDetails && layout().shortcuts}>
          <text
            fg={interactive() ? props.context.theme.text.base : props.context.theme.text.action.primary.disabled}
            attributes={interactive() ? 0 : TextAttributes.DIM}
            wrapMode="none"
            flexShrink={0}
          >
            {shortcut("command.palette.show")}{" "}
            <span style={interactive() ? { fg: props.context.theme.text.muted } : {}}>commands</span>
          </text>
        </Show>
      </Match>
      <Match when={props.mode === "shell"}>
        <text fg={props.context.theme.text.base} flexShrink={0}>
          esc{" "}
          <span style={{ fg: props.context.theme.text.muted }}>
            {dimensions().width < 44 ? "shell" : "exit shell mode"}
          </span>
        </text>
      </Match>
    </Switch>
  )
}

export default Plugin.define({
  id: "yukioshi.prompt.footer",
  setup(context) {
    context.ui.slot({
      append: "prompt.footer",
      render: (props) => {
        const config = useConfig().data
        const limits = useUsageLimits()
        const local = useLocal()
        // Read only when the user switches it on; the limits come from data the prompt already loads.
        const quota = () => {
          if (config.prompt?.footer?.quota !== true) return undefined
          const selected = local.model.current()
          const model = limits
            .models()
            .find((item) => item.providerID === selected?.providerID && item.id === selected?.modelID)
          const usage = model ? limits.usage(model) : undefined
          if (!usage) return undefined
          return usage.reached ? "Limit reached" : `${formatDollars(usage.left)} left`
        }
        return (
          <PromptFooter
            context={context}
            sessionID={props.sessionID}
            mode={props.mode}
            showDetails={props.showDetails}
            hints={config.prompt?.hints}
            parts={config.prompt?.footer}
            quota={quota()}
          />
        )
      },
    })
  },
})

function promptFooterLayout(input: { width: number; core: string[]; extras: string[]; shortcuts: string[] }) {
  const shortcuts = input.shortcuts.join(" · ")
  const available = Math.max(0, input.width - Math.min(28, Math.floor(input.width / 2)))
  // Progressively shed lower-priority extras (subagent breakdown, cache %) before hiding core context & cost.
  const candidates: string[][] = []
  for (let keep = input.extras.length; keep >= 0; keep--) {
    const items = [...input.core, ...input.extras.slice(0, keep)]
    if (items.length > 0) candidates.push(items)
  }
  for (const items of candidates) {
    const text = items.join(" · ")
    if (shortcuts && stringWidth(`${text} · ${shortcuts}`) <= available) {
      return { usage: items, shortcuts: true }
    }
  }
  for (const items of candidates) {
    const text = items.join(" · ")
    if (stringWidth(text) <= available) return { usage: items, shortcuts: false }
  }
  if (shortcuts && stringWidth(shortcuts) <= available) return { usage: [], shortcuts: true }
  return { usage: [], shortcuts: false }
}

function label(count: number, noun: string) {
  return count ? `${count} ${noun}${count === 1 ? "" : "s"}` : undefined
}
