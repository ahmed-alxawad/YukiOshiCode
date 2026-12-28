import { Plugin } from "@yukioshi/plugin/tui"
import { useToast } from "../../ui/toast"
import { SESSION_COLORS, parseSessionColor, sessionColor, setSessionColor } from "../../util/session-color"

export default Plugin.define({
  id: "yukioshi.color",
  setup(context) {
    context.ui.slot({
      append: "app",
      render() {
        const toast = useToast()
        context.keymap.layer(() => ({
          mode: "global",
          commands: [
            {
              // Palette and slash commands need a stable ID (keymap.tsx groupCommands).
              id: "yukioshi.color.session",
              title: "Prompt colour for this session",
              description: `Colour the prompt border of this session: ${SESSION_COLORS.join(", ")}, or off`,
              group: "Session",
              palette: true,
              slash: { name: "color", arguments: true },
              run(input) {
                const route = context.ui.router.current()
                if (route.type !== "session") {
                  toast.show({ message: "Open a session first", variant: "warning" })
                  return false
                }
                if (!input?.trim()) {
                  toast.show({
                    message: `Usage: /color ${SESSION_COLORS.join("|")}|off`,
                    variant: "info",
                  })
                  return false
                }
                const color = parseSessionColor(input)
                if (!color) {
                  toast.show({ message: `Unknown colour. Use ${SESSION_COLORS.join(", ")} or off`, variant: "warning" })
                  return false
                }
                setSessionColor(route.sessionID, color)
                const current = sessionColor(route.sessionID)
                toast.show({
                  message: current ? `Prompt colour set to ${current}` : "Prompt colour back to default",
                  variant: "success",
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
