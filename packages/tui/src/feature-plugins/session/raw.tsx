import { Plugin } from "@yukioshi/plugin/tui"
import { useToast } from "../../ui/toast"
import { toggleRawMode } from "../../ui/raw-mode"

export default Plugin.define({
  id: "yukioshi.raw",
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
              id: "yukioshi.raw.mouse",
              title: "Raw mouse selection",
              description: "Turn mouse capture off so the mouse selects and copies text as in a plain terminal",
              group: "Session",
              palette: true,
              slash: { name: "raw" },
              run() {
                // The toast names the way back, because the mouse stops working in the TUI while raw mode is on.
                if (toggleRawMode()) {
                  toast.show({
                    variant: "warning",
                    message: "Raw mode on: drag to select and copy. Run /raw again to get mouse control back.",
                  })
                  return
                }
                toast.show({ variant: "success", message: "Mouse control is back on" })
              },
            },
          ],
        }))
        return null
      },
    })
  },
})
