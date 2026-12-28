import { Plugin } from "@yukioshi/plugin/tui"
import { createMermaidCodeBlockRenderer } from "./markdown.js"
import { resolveYukiOshiDiagramPalette } from "./palette.js"

export default Plugin.define({
  id: "yukioshi.merman",
  setup(context) {
    context.markdown.registerCodeBlockRenderer(
      "mermaid",
      createMermaidCodeBlockRenderer(context.renderer, () => ({
        colors: resolveYukiOshiDiagramPalette(context.theme, context.themeMode),
      })),
    )
  },
})
