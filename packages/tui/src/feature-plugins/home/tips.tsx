import { Plugin } from "@yukioshi/plugin/tui"
import { Show } from "solid-js"
import { Tips } from "./tips-view"
import { hasConnectedProvider } from "../../util/connected-provider"

/** The tip line under the home prompt. Hidden by the tips.toggle command, and the choice is kept. */
export function HomeTips(props: { context: Plugin.Context }) {
  const [view, updateView] = props.context.storage.store("tips", { initial: { hidden: false } })
  const toggle = () =>
    void updateView((draft) => {
      draft.hidden = !draft.hidden
    }).catch((error) => console.error("Failed to save the tips setting", error))

  props.context.keymap.layer(() => ({
    commands: [
      {
        id: "tips.toggle",
        title: view.hidden ? "Show tips" : "Hide tips",
        group: "System",
        palette: true,
        run() {
          toggle()
          props.context.ui.dialog.clear()
        },
      },
    ],
    bindings: ["tips.toggle"],
  }))

  // Until the providers have loaded, the tip is not replaced by the sign-in hint.
  const connected = () => {
    const location = props.context.location
    const integrations = props.context.data.location.integration.list(location)
    const providers = props.context.data.location.provider.list(location)
    const models = props.context.data.location.model.list(location)
    if (!integrations || !providers || !models) return true
    return hasConnectedProvider({ integrations, providers, models })
  }

  return (
    <Show when={!view.hidden}>
      <box width="100%" maxWidth={75} alignItems="center" paddingTop={3} flexShrink={1}>
        <Tips context={props.context} connected={connected()} />
      </box>
    </Show>
  )
}

export default Plugin.define({
  id: "opencode.home.tips",
  setup(context) {
    context.ui.slot({
      prepend: "home.footer",
      render: () => <HomeTips context={context} />,
    })
  },
})
