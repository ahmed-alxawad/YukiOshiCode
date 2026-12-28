import HomeFooter from "../feature-plugins/home/footer"
import PromptBtw from "../feature-plugins/prompt/btw"
import SessionArchive from "../feature-plugins/session/archive"
import SessionRaw from "../feature-plugins/session/raw"
import SessionColor from "../feature-plugins/session/color"
import SessionTerminalSetup from "../feature-plugins/session/terminal-setup"
import SessionTerminalTitle from "../feature-plugins/session/terminal-title"
import PromptFooter from "../feature-plugins/prompt/footer"
import SidebarApiUsage from "../feature-plugins/sidebar/api-usage"
import SidebarContext from "../feature-plugins/sidebar/context"
import SidebarFiles from "../feature-plugins/sidebar/files"
import HomeTips from "../feature-plugins/home/tips"
import SidebarFooter from "../feature-plugins/sidebar/footer"
import SidebarLimit from "../feature-plugins/sidebar/limit"
import SidebarLiveUsage from "../feature-plugins/sidebar/live-usage"
import SidebarLsp from "../feature-plugins/sidebar/lsp"
import SidebarMcp from "../feature-plugins/sidebar/mcp"
import SidebarTodo from "../feature-plugins/sidebar/todo"
import SidebarUsage from "../feature-plugins/sidebar/usage"
import DiffViewer from "../feature-plugins/system/diff-viewer"
import Notifications from "../feature-plugins/system/notifications"
import Plugins from "../feature-plugins/system/plugins"
import Storybook from "../feature-plugins/system/storybook"
import WhichKey from "../feature-plugins/system/which-key"
import Stats from "../feature-plugins/system/stats"
import Latex from "@yukioshi/latex/plugin"
import Merman from "@yukioshi/merman/plugin"

export const builtins = [
  HomeFooter,
  HomeTips,
  PromptFooter,
  PromptBtw,
  SessionArchive,
  SessionRaw,
  SessionColor,
  SessionTerminalSetup,
  SessionTerminalTitle,
  SidebarContext,
  SidebarLimit,
  SidebarApiUsage,
  SidebarUsage,
  SidebarLiveUsage,
  SidebarMcp,
  SidebarLsp,
  SidebarTodo,
  SidebarFiles,
  SidebarFooter,
  Notifications,
  Plugins,
  Stats,
  WhichKey,
  Merman,
  Latex,
  // The storybook is a development tool; keep its route and palette commands out of
  // normal launches and register it only for YUKIOSHI_STORY runs.
  ...(process.env.YUKIOSHI_STORY ? [Storybook] : []),
  DiffViewer,
]
