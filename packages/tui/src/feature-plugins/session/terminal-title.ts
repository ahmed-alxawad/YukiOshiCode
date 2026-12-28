import { Plugin } from "@yukioshi/plugin/tui"
import { createEffect } from "solid-js"
import { useRenderer } from "@opentui/solid"
import { setTerminalTitle } from "../../util/renderer"
import { useToast } from "../../ui/toast"
import { statusTerminalTitle, statusTitle, toggleStatusTitle } from "../../ui/terminal-title"

export default Plugin.define({
  id: "yukioshi.terminal-title",
  setup(context) {
    context.ui.slot({
      append: "app",
      render() {
        const renderer = useRenderer()
        const toast = useToast()
        let shown = false
        createEffect(() => {
          if (!statusTitle()) {
            // Only clear a title this feature set; the default title is left alone.
            if (shown) setTerminalTitle(renderer, "")
            shown = false
            return
          }
          shown = true
          const route = context.ui.router.current()
          if (route.type !== "session") return setTerminalTitle(renderer, statusTerminalTitle({ running: false }))
          const session = context.data.session.get(route.sessionID)
          setTerminalTitle(
            renderer,
            statusTerminalTitle({
              title: session?.title,
              running: context.data.session.status(route.sessionID) === "running",
            }),
          )
        })
        context.keymap.layer(() => ({
          mode: "global",
          commands: [
            {
              // Palette and slash commands need a stable ID (keymap.tsx groupCommands).
              id: "yukioshi.terminal-title.status",
              title: "Terminal title shows status",
              description: "Show whether the session is working in the terminal title, or turn it off again",
              group: "Session",
              palette: true,
              slash: { name: "title" },
              run() {
                const on = toggleStatusTitle()
                toast.show({
                  variant: on ? "success" : "info",
                  message: on
                    ? "Terminal title shows status. Run /title again to turn it off."
                    : "Terminal title is back to normal",
                })
              },
            },
          ],
        }))
        return null
      },
    })
  },
})
