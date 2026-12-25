import { ensurePluginRuntime, provides } from "@yukioshi/plugin/runtime"
import { Plugin, PluginContextProvider, usePlugin } from "@yukioshi/plugin/tui"
import { ensureRuntimePluginSupport } from "@opentui/solid/runtime-plugin-support/configure"

ensurePluginRuntime()
ensureRuntimePluginSupport({
  additional: {
    "@yukioshi/plugin/tui": { Plugin, PluginContextProvider, usePlugin },
  },
  preserve: provides,
})
