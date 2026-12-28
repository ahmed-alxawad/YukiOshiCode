import { Argument, Flag, GlobalFlag } from "effect/cli"
import { Schema } from "effect"
import { CliFlag } from "../framework/flag"
import { Spec } from "../framework/spec"
import { inferServerURL, parseServerURL } from "../services/service-urls"
import { Updater } from "../services/updater"

export const PrintLogs = GlobalFlag.Setting("print-logs")({
  flag: Flag.Boolean("print-logs").pipe(
    Flag.withDescription("Print logs to stderr (server logs require --standalone)"),
    Flag.withDefault(false),
  ),
})

export const Pure = GlobalFlag.Setting("pure")({
  flag: Flag.Boolean("pure").pipe(
    Flag.withDescription("Run without external plugins, on a private server"),
    Flag.withDefault(false),
  ),
})

export const Standalone = GlobalFlag.Setting("standalone")({
  flag: Flag.Boolean("standalone").pipe(
    Flag.withDescription("Run with a private server instead of the background service"),
    Flag.withDefault(false),
  ),
})

export const Server = GlobalFlag.Setting("server")({
  flag: Flag.String("server").pipe(
    Flag.withDescription("Connect to a server URL instead of the background service"),
    Flag.mapTryCatch(inferServerURL, () => "Expected an http(s) server URL or a host such as example.com"),
    Flag.optional,
  ),
})

const ServerFlags = [Standalone, Server] as const

declare const YUKIOSHI_CLI_NAME: string | undefined

const ServerParams = {
  standalone: Standalone.flag,
  server: Server.flag,
}

const serverURLFlag = (description: string) =>
  Flag.String("url").pipe(
    Flag.withDescription(description),
    Flag.mapTryCatch(
      parseServerURL,
      () => "Expected an HTTP(S) server URL without credentials, query parameters, or a fragment",
    ),
    Flag.optional,
  )

const SkillLocation = {
  global: Flag.Boolean("global").pipe(
    Flag.withDescription("Install for every project (default)"),
    Flag.withDefault(false),
  ),
  project: Flag.Boolean("project").pipe(
    Flag.withDescription("Install into this project's .opencode folder (needs a trusted project)"),
    Flag.withDefault(false),
  ),
}

const PermissionParams = {
  auto: Flag.Boolean("auto").pipe(
    Flag.withDescription("Auto-approve permissions that are not explicitly denied"),
    Flag.withDefault(false),
  ),
  yolo: Flag.Boolean("yolo").pipe(Flag.withDefault(false), Flag.withHidden),
  dangerouslySkipPermissions: Flag.Boolean("dangerously-skip-permissions").pipe(
    Flag.withDefault(false),
    Flag.withHidden,
  ),
}

const VerifyParams = {
  verify: Flag.Boolean("verify").pipe(
    Flag.withDescription("Run the project's checks on the files each finished turn changed (off by default)"),
    Flag.withDefault(false),
  ),
  skipVerify: Flag.Boolean("skip-verify").pipe(
    Flag.withDescription("Report the checks after each turn as skipped"),
    Flag.withDefault(false),
  ),
}

const LoginParams = {
  target: Argument.String("target").pipe(
    Argument.withDescription("Integration ID, name, or well-known provider URL"),
    Argument.optional,
  ),
  method: Flag.String("method").pipe(Flag.withDescription("Authentication method ID"), Flag.optional),
  answer: Flag.String("answer").pipe(
    Flag.withDescription("Provider form answer (key=value; repeat for multiple fields)"),
    Flag.atMost(100),
  ),
}

const SessionParams = {
  directory: Argument.String("directory").pipe(
    Argument.withDescription("Directory to start YukiOshi in"),
    Argument.optional,
  ),
  continue: Flag.Boolean("continue").pipe(
    Flag.withAlias("c"),
    Flag.withDescription("Continue the last session"),
    Flag.withDefault(false),
  ),
  session: Flag.String("session").pipe(
    Flag.withAlias("s"),
    Flag.withDescription("Session ID to continue, or to create if it does not exist"),
    Flag.optional,
  ),
  prompt: Flag.String("prompt").pipe(Flag.withAlias("p"), Flag.withDescription("Prompt to use"), Flag.optional),
}

const Root = Spec.make(typeof YUKIOSHI_CLI_NAME === "string" ? YUKIOSHI_CLI_NAME : "yukioshi", {
  description: "YukiOshi command line interface",
  params: {
    ...ServerParams,
    ...PermissionParams,
    ...SessionParams,
    ...VerifyParams,
    worktree: CliFlag.optionalValue("worktree", "name").pipe(
      Flag.withAlias("w"),
      Flag.withDescription("Start in a new git worktree, optionally with this name"),
    ),
    model: Flag.String("model").pipe(
      Flag.withAlias("m"),
      Flag.withDescription("Model to use in the format provider/model"),
      Flag.optional,
    ),
    agent: Flag.String("agent").pipe(
      Flag.withDescription("Mode or agent: build, plan, goal, reasoning, research, auto, or a custom agent"),
      Flag.optional,
    ),
    fork: Flag.Boolean("fork").pipe(
      Flag.withDescription("Fork the session when continuing (use with --continue or --session)"),
      Flag.withDefault(false),
    ),
    mini: Flag.Boolean("mini").pipe(
      Flag.withDescription("Start the minimal interactive interface"),
      Flag.withDefault(false),
    ),
    replay: Flag.Boolean("replay").pipe(
      Flag.withDescription("Replay the session history in the mini interface (disable with --no-replay)"),
      Flag.optional,
    ),
    replayLimit: Flag.Int("replay-limit").pipe(
      Flag.withDescription("Replay only the newest N messages (needs --mini)"),
      Flag.optional,
    ),
    demo: Flag.Boolean("demo").pipe(Flag.withDefault(false), Flag.withHidden),
  },
  commands: [
    Spec.make("upgrade", {
      description: "Upgrade YukiOshi to the latest or a specific version",
      aliases: ["update"],
      params: {
        target: Argument.String("target").pipe(
          Argument.withDescription("Version to upgrade to (with or without a leading v)"),
          Argument.optional,
        ),
        method: Flag.Literals("method", Updater.methods).pipe(
          Flag.withAlias("m"),
          Flag.withDescription("Installation method to use"),
          Flag.optional,
        ),
        background: Flag.Boolean("background").pipe(
          Flag.withDescription("Run the daily update check silently (used by YukiOshi itself)"),
          Flag.withDefault(false),
        ),
        check: Flag.Boolean("check").pipe(
          Flag.withDescription("Show the current and newest version without installing anything"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("changelog", {
      description: "Show where the release notes of a version are (default: the installed version)",
      params: {
        version: Argument.String("version").pipe(
          Argument.withDescription("Version to show (with or without a leading v)"),
          Argument.optional,
        ),
      },
    }),
    Spec.make("trust", {
      description: "Allow this project to run its own hooks, plugins, MCP servers, formatters and LSP servers",
      params: {
        directory: Argument.String("directory").pipe(
          Argument.withDescription("Project folder (defaults to the current directory)"),
          Argument.optional,
        ),
        revoke: Flag.Boolean("revoke").pipe(
          Flag.withDescription("Remove previously granted project trust"),
          Flag.withDefault(false),
        ),
        status: Flag.Boolean("status").pipe(
          Flag.withDescription("Show whether the project is trusted without changing it"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("uninstall", {
      description: "Uninstall YukiOshi, keeping session data, configuration, and state",
      params: {
        keepConfig: Flag.Boolean("keep-config").pipe(
          Flag.withAlias("c"),
          Flag.withDescription(
            "Keep configuration (always kept: only the cache is removed; this flag changes nothing)",
          ),
          Flag.withDefault(false),
        ),
        keepData: Flag.Boolean("keep-data").pipe(
          Flag.withAlias("d"),
          Flag.withDescription("Keep session data (always kept: only the cache and code search files are removed)"),
          Flag.withDefault(false),
        ),
        dryRun: Flag.Boolean("dry-run").pipe(
          Flag.withDescription("Show what would be removed without removing"),
          Flag.withDefault(false),
        ),
        force: Flag.Boolean("force").pipe(
          Flag.withAlias("f"),
          Flag.withDescription("Skip confirmation prompts"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("completion", {
      description: "Print a shell completion script (bash, zsh, fish or powershell)",
      params: {
        shell: Argument.Literals("shell", ["bash", "zsh", "fish", "powershell"]).pipe(
          Argument.withDescription("Shell to write the script for (default: the shell in $SHELL)"),
          Argument.optional,
        ),
      },
    }),
    Spec.make("acp", {
      description: "Start an Agent Client Protocol server",
      params: {
        login: Flag.Boolean("login").pipe(
          Flag.withDescription("Run auth login instead of starting the server"),
          Flag.withDefault(false),
        ),
        cwd: Flag.String("cwd").pipe(Flag.withDescription("Working directory"), Flag.optional),
      },
    }),
    Spec.make("api", {
      description: "Make a request to the running server",
      globalFlags: ServerFlags,
      params: {
        request: Argument.String("operation | method path").pipe(
          Argument.withDescription("OpenAPI operation ID, or an HTTP method followed by a path"),
          Argument.variadic({ min: 1, max: 2 }),
        ),
        data: Flag.String("data").pipe(Flag.withAlias("d"), Flag.withDescription("Request body"), Flag.optional),
        header: Flag.String("header").pipe(
          Flag.withAlias("H"),
          Flag.withDescription("Request header in name:value form"),
          Flag.atMost(100),
        ),
        param: Flag.KeyValuePair("param").pipe(Flag.withDescription("OpenAPI path or query parameter"), Flag.optional),
      },
    }),
    Spec.make("debug", {
      description: "Debugging and troubleshooting tools",
      commands: [
        Spec.make("agents", { description: "List all agents", globalFlags: ServerFlags }),
        Spec.make("skill", { description: "List all available skills", globalFlags: ServerFlags }),
        Spec.make("agentd", { description: "Show the agent backend program and its version" }),
        Spec.make("vm-image", {
          description: "Agent image of the optional VM: show it and pull it after your yes at a terminal",
          commands: [
            Spec.make("pull", {
              description: "Show the image, its source and size, then pull it only after you answer yes at a terminal",
              params: {
                image: Argument.String("image").pipe(Argument.withDescription("Image name, such as yukioshi-agents:1")),
                engine: Flag.Literals("engine", ["podman", "docker"]).pipe(
                  Flag.withDescription("Container engine that pulls the image"),
                  Flag.withDefault("podman"),
                ),
                yes: Flag.Boolean("yes").pipe(
                  Flag.withDescription("Skip the question (a terminal is still required)"),
                  Flag.withDefault(false),
                ),
              },
            }),
          ],
        }),
        Spec.make("vm-signin", {
          description: "Sign the agents of the optional VM in once: one sign-in volume per agent, kept by you",
          commands: [
            Spec.make("login", {
              description: "Sign an agent in, in your terminal, inside a container that has only its sign-in volume",
              params: {
                agent: Argument.Literals("agent", ["claude", "codex", "antigravity", "opencode"]).pipe(
                  Argument.withDescription("Agent to sign in"),
                ),
                command: Argument.String("words").pipe(
                  Argument.withDescription("Words for the agent program, passed after --"),
                  Argument.variadic({ min: 0 }),
                ),
                image: Flag.String("image").pipe(Flag.withDescription("Agent image that contains the agent program")),
                engine: Flag.Literals("engine", ["podman", "docker"]).pipe(
                  Flag.withDescription("Container engine that runs the sign-in"),
                  Flag.withDefault("podman"),
                ),
              },
            }),
            Spec.make("status", {
              description: "Show, per agent, whether its sign-in volume exists and is in use; it never looks inside",
              params: {
                engine: Flag.Literals("engine", ["podman", "docker"]).pipe(
                  Flag.withDescription("Container engine that holds the volumes"),
                  Flag.withDefault("podman"),
                ),
              },
            }),
            Spec.make("remove", {
              description: "Remove one agent's sign-in volume after you type yes at a terminal",
              params: {
                agent: Argument.Literals("agent", ["claude", "codex", "antigravity", "opencode"]).pipe(
                  Argument.withDescription("Agent whose sign-in to remove"),
                ),
                engine: Flag.Literals("engine", ["podman", "docker"]).pipe(
                  Flag.withDescription("Container engine that holds the volume"),
                  Flag.withDefault("podman"),
                ),
              },
            }),
          ],
        }),
        Spec.make("agent", {
          description: "Show the configuration of one agent as JSON",
          globalFlags: ServerFlags,
          params: { name: Argument.String("name").pipe(Argument.withDescription("Agent name")) },
        }),
        Spec.make("config", { description: "List configuration sources", globalFlags: ServerFlags }),
        Spec.make("heap-dump", {
          description: "Write a heap snapshot of the running server and print its path",
          globalFlags: [Server],
          params: {
            directory: Flag.String("directory").pipe(
              Flag.withDescription("Directory to write the snapshot into instead of the server's log directory"),
              Flag.optional,
            ),
          },
        }),
        Spec.make("repo-map", {
          description: "Print the repo map that repo_map.enabled adds to the system context",
          globalFlags: ServerFlags,
          params: {
            tokens: Flag.Int("tokens").pipe(
              Flag.withDescription("Token budget (default: repo_map.tokens or 1024)"),
              Flag.optional,
            ),
          },
        }),
        Spec.make("sandbox", {
          description: "Show whether the OS sandbox can run here and what it means for shell commands",
          globalFlags: ServerFlags,
          params: {
            format: Flag.Literals("format", ["default", "json"]).pipe(
              Flag.withDescription("Output format"),
              Flag.withDefault("default"),
            ),
          },
        }),
        Spec.make("startup", { description: "Print the time since the process started, in milliseconds" }),
        Spec.make("info", {
          description: "Show the version, operating system, terminal and data folder for a bug report",
        }),
        Spec.make("scrap", { description: "List all known projects", globalFlags: ServerFlags }),
        Spec.make("file", {
          description: "File system debugging utilities",
          commands: [
            Spec.make("search", {
              description: "Search files of the project by name",
              globalFlags: ServerFlags,
              params: { query: Argument.String("query").pipe(Argument.withDescription("Search query")) },
            }),
            Spec.make("list", {
              description: "List the files of a directory",
              globalFlags: ServerFlags,
              params: { path: Argument.String("path").pipe(Argument.withDescription("Directory to list")) },
            }),
            Spec.make("read", {
              description: "Read a file as JSON with base64 content",
              globalFlags: ServerFlags,
              params: { path: Argument.String("path").pipe(Argument.withDescription("File to read")) },
            }),
          ],
        }),
        Spec.make("paths", {
          description: "Show global paths (data, config, cache, state)",
          params: {
            name: Argument.Literals("name", [
              "db",
              "home",
              "data",
              "config",
              "cache",
              "state",
              "tmp",
              "bin",
              "log",
              "repos",
            ]).pipe(
              Argument.withDescription(
                "Print only one path: db, home, data, config, cache, state, tmp, bin, log, repos",
              ),
              Argument.optional,
            ),
          },
        }),
      ],
    }),
    Spec.make("auth", {
      description: "manage integrations and credentials",
      aliases: ["providers"],
      globalFlags: ServerFlags,
      commands: [
        Spec.make("list", {
          description: "list integrations and credentials",
          params: {
            format: Flag.Literals("format", ["default", "json"]).pipe(
              Flag.withDescription("Output format"),
              Flag.withDefault("default"),
            ),
          },
        }),
        Spec.make("login", {
          description: "connect an integration",
          params: LoginParams,
        }),
        Spec.make("logout", {
          description: "log out of a saved account",
          params: {
            target: Argument.String("target").pipe(
              Argument.withDescription("Integration ID or name"),
              Argument.optional,
            ),
            credential: Argument.String("credential").pipe(
              Argument.withDescription("Credential ID or label (opens an account picker when omitted)"),
              Argument.optional,
            ),
          },
        }),
        Spec.make("export", {
          description: "print stored credentials, including secrets, as JSON",
          params: {
            target: Argument.String("target").pipe(
              Argument.withDescription("Integration ID or name (exports every integration when omitted)"),
              Argument.optional,
            ),
          },
        }),
        Spec.make("import", {
          description: "import credentials exported by auth export",
          params: {
            file: Argument.String("file").pipe(
              Argument.withDescription("JSON file to import (reads stdin when omitted)"),
              Argument.optional,
            ),
          },
        }),
        Spec.make("switch", {
          description: "switch the active account for an integration",
          params: {
            target: Argument.String("target").pipe(
              Argument.withDescription("Integration ID or name"),
              Argument.optional,
            ),
            credential: Argument.String("credential").pipe(
              Argument.withDescription("Credential ID or label (opens an account picker when omitted)"),
              Argument.optional,
            ),
          },
        }),
      ],
    }),
    Spec.make("login", {
      description: "Connect an integration (alias for auth login)",
      hidden: true,
      globalFlags: ServerFlags,
      params: LoginParams,
    }),
    Spec.make("mcp", {
      description: "Manage MCP (Model Context Protocol) servers",
      commands: [
        Spec.make("list", {
          description: "List configured MCP servers and their status",
          globalFlags: ServerFlags,
        }),
        Spec.make("add", {
          description: "Add an MCP server to your configuration",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Name of the MCP server")),
            command: Argument.String("command").pipe(
              Argument.withDescription("Command and arguments for a local server, passed after --"),
              Argument.variadic({ min: 0 }),
            ),
            url: Flag.String("url").pipe(Flag.withDescription("URL for a remote MCP server"), Flag.optional),
            header: Flag.KeyValuePair("header").pipe(
              Flag.withDescription("HTTP header for a remote server, as name=value"),
              Flag.optional,
            ),
            env: Flag.KeyValuePair("env").pipe(
              Flag.withDescription("Environment variable for a local server, as name=value"),
              Flag.optional,
            ),
            global: Flag.Boolean("global").pipe(
              Flag.withDescription("Write to the global config instead of the project config"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("auth", {
          description: "Authenticate with an OAuth-capable remote MCP server",
          globalFlags: ServerFlags,
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Name of the MCP server"), Argument.optional),
          },
        }),
        Spec.make("debug", {
          description: "Show the status of one MCP server",
          globalFlags: ServerFlags,
          params: { name: Argument.String("name").pipe(Argument.withDescription("Name of the MCP server")) },
        }),
        Spec.make("logout", {
          description: "Remove stored OAuth credentials for an MCP server",
          globalFlags: ServerFlags,
          params: { name: Argument.String("name").pipe(Argument.withDescription("Name of the MCP server")) },
        }),
      ],
    }),
    Spec.make("plugin", {
      description: "Manage plugins",
      commands: [
        Spec.make("list", {
          description: "List plugins",
          globalFlags: ServerFlags,
          params: {
            builtin: Flag.Boolean("builtin").pipe(
              Flag.withDescription("Include built-in server plugins"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("add", {
          description: "Install a plugin: an npm or Git package, or a Claude Code plugin or marketplace from a git URL",
          params: {
            package: Argument.String("package").pipe(
              Argument.withDescription("npm registry or Git package specifier, or a git URL of a Claude Code plugin or marketplace"),
            ),
            extra: Argument.String("plugin").pipe(
              Argument.withDescription("Plugin name within a marketplace repository"),
              Argument.optional,
            ),
            name: Flag.String("name").pipe(
              Flag.withDescription("Folder name to install a Claude Code plugin under; defaults to the plugin name"),
              Flag.optional,
            ),
            global: Flag.Boolean("global").pipe(
              Flag.withAlias("g"),
              Flag.withDescription("Install in the global config (this is always the case)"),
              Flag.withDefault(false),
            ),
            force: Flag.Boolean("force").pipe(
              Flag.withAlias("f"),
              Flag.withDescription("Replace an existing package plugin version (this is always the case)"),
              Flag.withDefault(false),
            ),
            yes: Flag.Boolean("yes").pipe(
              Flag.withAlias("y"),
              Flag.withDescription("Install a Claude Code plugin without the review of what it installs"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("check", {
          description: "Check package plugins for updates",
          globalFlags: ServerFlags,
          params: {
            target: Argument.String("target").pipe(
              Argument.withDescription("Configured package target"),
              Argument.optional,
            ),
          },
        }),
        Spec.make("update", {
          description: "Update package plugins",
          globalFlags: ServerFlags,
          params: {
            target: Argument.String("target").pipe(
              Argument.withDescription("Configured package target; omit to update all outdated plugins"),
              Argument.optional,
            ),
            yes: Flag.Boolean("yes").pipe(
              Flag.withDescription("Install the updates without asking (the changes are still shown first)"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("remove", {
          description: "Remove a plugin from global configuration",
          params: {
            package: Argument.String("package").pipe(Argument.withDescription("configured package specifier")),
          },
        }),
      ],
    }),
    Spec.make("agent", {
      description: "Create, list, show and check agents",
      commands: [
        Spec.make("validate", {
          description:
            "Check the agent files YukiOshi reads: unknown fields, invalid agents, ignored settings and duplicate names",
          params: {
            format: Flag.Literals("format", ["default", "json"]).pipe(
              Flag.withDescription("Output format"),
              Flag.withDefault("default"),
            ),
          },
        }),
        Spec.make("list", { description: "List the agents this project and your config provide", globalFlags: ServerFlags }),
        Spec.make("show", {
          description: "Show one agent",
          globalFlags: ServerFlags,
          params: { name: Argument.String("name").pipe(Argument.withDescription("Agent name")) },
        }),
        Spec.make("create", {
          description: "Create an agent file (never overwrites one)",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Agent name")),
            description: Flag.String("description").pipe(
              Flag.withDescription("What the agent is for"),
              Flag.optional,
            ),
            mode: Flag.Literals("mode", ["subagent", "primary", "all"]).pipe(
              Flag.withDescription("Where the agent can run"),
              Flag.withDefault("subagent"),
            ),
            project: Flag.Boolean("project").pipe(
              Flag.withDescription("Write into this project's .yukioshi folder instead of the global config"),
              Flag.withDefault(false),
            ),
            path: Flag.String("path").pipe(
              Flag.withDescription("Directory to write the agent file into (its agents folder)"),
              Flag.optional,
            ),
            permissions: Flag.String("permissions").pipe(
              Flag.withAlias("tools"),
              Flag.withDescription(
                "Comma-separated permissions to allow, all others are denied (default: all): bash, read, edit, glob, grep, webfetch, task, todowrite, websearch, lsp, skill",
              ),
              Flag.optional,
            ),
            model: Flag.String("model").pipe(
              Flag.withAlias("m"),
              Flag.withDescription("Model the agent runs with, in the format provider/model"),
              Flag.optional,
            ),
          },
        }),
      ],
    }),
    Spec.make("skill", {
      description: "Install, list, or remove skills from git repositories, folders, or archives",
      commands: [
        Spec.make("add", {
          description: "Install the skills found in git repositories, folders, or .zip/.tar.gz archives",
          params: {
            sources: Argument.String("source").pipe(
              Argument.withDescription("Git URL, folder, or .zip/.tar.gz archive"),
              Argument.variadic({ min: 0 }),
            ),
            select: Flag.String("select").pipe(
              Flag.withDescription("Install only these skills (comma-separated names)"),
              Flag.optional,
            ),
            list: Flag.Boolean("list").pipe(
              Flag.withDescription("Show the skills found in the sources without installing"),
              Flag.withDefault(false),
            ),
            force: Flag.Boolean("force").pipe(
              Flag.withDescription("Replace a source that is already installed"),
              Flag.withDefault(false),
            ),
            name: Flag.String("name").pipe(
              Flag.withDescription("Folder name to install under (one source only); defaults to the repository name"),
              Flag.optional,
            ),
            fromFile: Flag.String("from-file").pipe(
              Flag.withDescription("Read sources from a file, one per line (# for comments)"),
              Flag.optional,
            ),
            global: SkillLocation.global,
            project: SkillLocation.project,
          },
        }),
        Spec.make("list", {
          description: "List the skills installed from git, folders, or archives",
          params: { global: SkillLocation.global, project: SkillLocation.project },
        }),
        Spec.make("update", {
          description:
            "Re-fetch an installed skill source. Local edits are kept: the update stops unless --force is given",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Installed skill source name")),
            force: Flag.Boolean("force").pipe(
              Flag.withDescription("Replace the installed copy even when it has local edits"),
              Flag.withDefault(false),
            ),
            global: SkillLocation.global,
            project: SkillLocation.project,
          },
        }),
        Spec.make("doctor", {
          description: "Show how much context each installed skill's name and description take (local only, no network)",
        }),
        Spec.make("journey", {
          description: "Timeline of the skills the agent learned for itself, and which were retired (reads local files only)",
        }),
        Spec.make("pin", {
          description: "Pin one of your global skills so it cannot be archived or removed until unpinned",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Global skill folder name")),
          },
        }),
        Spec.make("unpin", {
          description: "Unpin a global skill, so it can be archived or removed again",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Global skill folder name")),
          },
        }),
        Spec.make("archive", {
          description:
            "Move one of your global skills out of the loaded skills into the archive (never deleted or overwritten; pinned skills are refused)",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Global skill folder name")),
          },
        }),
        Spec.make("restore", {
          description: "Move the newest archived copy of a global skill back into the loaded skills (never overwrites)",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Global skill folder name")),
          },
        }),
        Spec.make("remove", {
          description: "Remove a skill source installed by skill add",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Installed skill source name")),
            global: SkillLocation.global,
            project: SkillLocation.project,
          },
        }),
      ],
    }),
    Spec.make("hooks", {
      description: "Inspect the hooks configured for this project and your global config",
      commands: [
        Spec.make("list", {
          description:
            "List configured hooks, where each comes from, and which are not active. Secrets are masked; no hook is run",
        }),
      ],
    }),
    Spec.make("db", {
      description: "Database tools: run a SQL statement, open the database in sqlite3, or print its path",
      params: {
        query: Argument.String("query").pipe(Argument.withDescription("SQL statement to execute"), Argument.optional),
        format: Flag.Literals("format", ["json", "tsv"]).pipe(
          Flag.withDescription("Output format of a SQL statement"),
          Flag.withDefault("tsv"),
        ),
      },
      commands: [Spec.make("path", { description: "Print the database file path" })],
    }),
    Spec.make("models", {
      description: "List all available models",
      globalFlags: ServerFlags,
      params: {
        provider: Argument.String("provider").pipe(
          Argument.withDescription("Provider ID to list the models of"),
          Argument.optional,
        ),
        verbose: Flag.Boolean("verbose").pipe(
          Flag.withDescription("Also print each model as JSON (includes metadata like costs)"),
          Flag.withDefault(false),
        ),
        refresh: Flag.Boolean("refresh").pipe(
          Flag.withDescription("Refresh the models cache from models.dev"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("jobs", {
      description:
        "Run and manage background AI agent jobs (start, list, check status, answer, stop, and more)",
      params: {
        words: Argument.String("words").pipe(
          Argument.withDescription("Command and its values, e.g.: list, run claude \"fix the bug\", status <job>, answer <job> <request> allow"),
          Argument.variadic({ min: 0 }),
        ),
        json: Flag.Boolean("json").pipe(Flag.withDescription("Print the answer as JSON"), Flag.withDefault(false)),
        stdin: Flag.Boolean("stdin").pipe(
          Flag.withDescription("For scripts: read one JSON command per line and print one JSON reply per line"),
          Flag.withDefault(false),
        ),
        agent: Flag.String("agent").pipe(
          Flag.withDescription("Agent: claude, codex, antigravity (short: agy), opencode or auto (start, list, status, plan)"),
          Flag.optional,
        ),
        new: Flag.Boolean("new").pipe(Flag.withDescription("Start in a new session"), Flag.withDefault(false)),
        pick: Flag.Boolean("pick").pipe(Flag.withDescription("Choose an earlier conversation from a list (interactive terminal only)"), Flag.withDefault(false)),
        session: Flag.String("session").pipe(Flag.withDescription("Session id to start in"), Flag.optional),
        model: Flag.String("model").pipe(Flag.withDescription("Model for the job (start, plan)"), Flag.optional),
        title: Flag.String("title").pipe(Flag.withDescription("Short title of the job (start)"), Flag.optional),
        worktree: Flag.Boolean("worktree").pipe(
          Flag.withDescription("Give the job its own separate copy of your project folder (start)"),
          Flag.withDefault(false),
        ),
        seconds: Flag.Int("seconds").pipe(
          Flag.withDescription("Maximum seconds to wait, up to 600 (wait)"),
          Flag.optional,
        ),
        scope: Flag.String("scope").pipe(Flag.withDescription("How long the permission lasts: once, or for the whole session (answer)"), Flag.optional),
        option: Flag.String("option").pipe(Flag.withDescription("The id of the chosen option (answer)"), Flag.optional),
        text: Flag.String("text").pipe(Flag.withDescription("The text of a reply (answer)"), Flag.optional),
        fresh: Flag.Boolean("fresh").pipe(
          Flag.withDescription("Read the quota again instead of the last reading (usage)"),
          Flag.withDefault(false),
        ),
        all: Flag.Boolean("all").pipe(Flag.withDescription("List every job of every folder, page by page (list)"), Flag.withDefault(false)),
        agents: Flag.Boolean("agents").pipe(
          Flag.withDescription("List the agents and what each can do, instead of the jobs (list)"),
          Flag.withDefault(false),
        ),
        yes: Flag.Boolean("yes").pipe(
          Flag.withDescription("Confirm installing or removing the background service (needed for install and remove)"),
          Flag.withDefault(false),
        ),
        mode: Flag.String("mode").pipe(
          Flag.withDescription(
            "Permission mode of the jobs: manual, auto, auto-all, plan or review; for send: steer or queue",
          ),
          Flag.optional,
        ),
        network: Flag.String("network").pipe(
          Flag.withDescription(
            "Network access for the job: off (no internet), service (default: only the sites its agent needs), or full (unrestricted)",
          ),
          Flag.optional,
        ),
      },
    }),
    Spec.make("status", {
      description: "Show the version, paths and background service state, without the TUI (reads only, starts nothing)",
    }),
    Spec.make("logs", {
      description: "Show the log file path and its last lines, secrets masked (log file: yukioshi-<channel>.log in the data folder's log directory)",
      params: {
        lines: Flag.Int("lines").pipe(Flag.withDescription("Number of lines to show"), Flag.withDefault(50)),
      },
    }),
    Spec.make("dump", {
      description: "Write a local diagnostic file with secrets masked; nothing is sent anywhere",
      params: {
        out: Flag.String("out").pipe(
          Flag.withDescription("File to write instead of a new file in the state folder's diagnostics directory"),
          Flag.optional,
        ),
      },
    }),
    Spec.make("backup", {
      description: "Write a private archive of settings, skills, commands, agents and pins; secrets are masked or left out",
      params: {
        out: Flag.String("out").pipe(
          Flag.withDescription("File to write; it must not exist yet (default: a new file in the state folder's backups directory)"),
          Flag.optional,
        ),
      },
    }),
    Spec.make("import-backup", {
      description: "Restore a backup file: shows what would change first; never overwrites silently, hooks and permissions need your yes",
      params: {
        file: Argument.String("file").pipe(Argument.withDescription("Backup file made by yukioshi backup")),
        yes: Flag.Boolean("yes").pipe(
          Flag.withDescription("Create the new files without asking (does not confirm hooks, commands, permissions or replacements)"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("bug-report", {
      description: "Write a redacted bug report file locally, only after you answer yes (or pass --yes); nothing is sent",
      params: {
        yes: Flag.Boolean("yes").pipe(
          Flag.withDescription("Write the report without asking"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("doctor", {
      description: "Check the install, config, providers and tools",
      params: {
        network: Flag.Boolean("network").pipe(
          Flag.withDescription("Also check that the provider hosts can be reached"),
          Flag.withDefault(false),
        ),
        format: Flag.Literals("format", ["text", "json"]).pipe(
          Flag.withDescription("Output format"),
          Flag.withDefault("text"),
        ),
      },
    }),
    Spec.make("stats", {
      description: "Show shareable usage statistics",
      globalFlags: ServerFlags,
      params: {
        days: Flag.Int("days").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
          Flag.withDescription("Show the last N days; 0 means today"),
          Flag.optional,
        ),
        year: Flag.Int("year").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isBetween({ minimum: 1970, maximum: 9_999 }))),
          Flag.withDescription("Show a calendar year"),
          Flag.optional,
        ),
        all: Flag.Boolean("all").pipe(Flag.withDescription("Show lifetime statistics"), Flag.withDefault(false)),
        project: Flag.String("project").pipe(
          Flag.withDescription('Filter by project ID, or use "." for the current project'),
          Flag.optional,
        ),
        models: Flag.Boolean("models").pipe(Flag.withDescription("Show model usage"), Flag.withDefault(false)),
        tools: Flag.Boolean("tools").pipe(Flag.withDescription("Show tool reliability"), Flag.withDefault(false)),
        cost: Flag.Boolean("cost").pipe(Flag.withDescription("Show cost and token details"), Flag.withDefault(false)),
        full: Flag.Boolean("full").pipe(Flag.withDescription("Show every detailed section"), Flag.withDefault(false)),
        limit: Flag.Int("limit").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(1))),
          Flag.withDescription("Number of rows in detailed sections"),
          Flag.withDefault(5),
        ),
        json: Flag.Boolean("json").pipe(Flag.withDescription("Output statistics as JSON"), Flag.withDefault(false)),
      },
    }),
    Spec.make("mini", {
      description: "Start the minimal interactive interface",
      globalFlags: ServerFlags,
      params: {
        continue: Flag.Boolean("continue").pipe(
          Flag.withAlias("c"),
          Flag.withDescription("Continue the last session"),
          Flag.withDefault(false),
        ),
        session: Flag.String("session").pipe(
          Flag.withAlias("s"),
          Flag.withDescription("Session ID to continue, or to create if it does not exist"),
          Flag.optional,
        ),
        fork: Flag.Boolean("fork").pipe(
          Flag.withDescription("Fork the session when continuing"),
          Flag.withDefault(false),
        ),
        replay: Flag.Boolean("replay").pipe(
          Flag.withDescription("Restore session history on resume and resize (disable with --no-replay)"),
          Flag.optional,
        ),
        replayLimit: Flag.Int("replay-limit").pipe(
          Flag.withDescription("Limit replay to the newest N messages (default: 200)"),
          Flag.optional,
        ),
        model: Flag.String("model").pipe(
          Flag.withAlias("m"),
          Flag.withDescription("Model to use in the format provider/model"),
          Flag.optional,
        ),
        agent: Flag.String("agent").pipe(Flag.withDescription("Agent to use"), Flag.optional),
        prompt: Flag.String("prompt").pipe(Flag.withAlias("p"), Flag.withDescription("Prompt to use"), Flag.optional),
        demo: Flag.Boolean("demo").pipe(Flag.withDefault(false), Flag.withHidden),
      },
    }),
    Spec.make("run", {
      description: "Run YukiOshi with a message",
      globalFlags: ServerFlags,
      params: {
        message: Argument.String("message").pipe(
          Argument.withDescription("Message to send"),
          Argument.variadic({ min: 0 }),
        ),
        continue: Flag.Boolean("continue").pipe(
          Flag.withAlias("c"),
          Flag.withDescription("Continue the last session"),
          Flag.withDefault(false),
        ),
        session: Flag.String("session").pipe(
          Flag.withAlias("s"),
          Flag.withDescription("Session ID to continue, or to create if it does not exist"),
          Flag.optional,
        ),
        fork: Flag.Boolean("fork").pipe(
          Flag.withDescription("Fork the session before continuing"),
          Flag.withDefault(false),
        ),
        worktree: CliFlag.optionalValue("worktree", "name").pipe(
          Flag.withAlias("w"),
          Flag.withDescription("Start a new session in a new git worktree, optionally with this name"),
        ),
        model: Flag.String("model").pipe(
          Flag.withAlias("m"),
          Flag.withDescription("Model to use in the format provider/model#variant"),
          Flag.optional,
        ),
        agent: Flag.String("agent").pipe(Flag.withDescription("Agent to use"), Flag.optional),
        format: Flag.Literals("format", ["default", "json", "stream-json"]).pipe(
          Flag.withDescription("Output format; json and stream-json print one JSON line per event"),
          Flag.withDefault("default"),
        ),
        inputFormat: Flag.Literals("input-format", ["stream-json"]).pipe(
          Flag.withDescription(
            'Read prompts from stdin, one {"prompt": "..."} JSON object per line; each prompt is one turn, run in order',
          ),
          Flag.optional,
        ),
        file: Flag.String("file").pipe(
          Flag.withAlias("f"),
          Flag.withDescription("File to attach to the message"),
          Flag.atMost(100),
        ),
        title: Flag.String("title").pipe(Flag.withDescription("Session title"), Flag.optional),
        archived: Flag.Boolean("archived").pipe(
          Flag.withDescription(
            "Create the session archived so it stays out of session lists (useful for scripted or CI runs)",
          ),
          Flag.withDefault(false),
        ),
        thinking: Flag.Boolean("thinking").pipe(Flag.withDescription("Show thinking blocks"), Flag.withDefault(false)),
        ...VerifyParams,
        summary: Flag.Boolean("summary").pipe(
          Flag.withDescription("Print the files changed by the run on stderr after it (--no-summary to turn off)"),
          Flag.withDefault(true),
        ),
        architect: Flag.String("architect").pipe(
          Flag.withDescription("Architect/editor mode: <planner>[,<editor>] as provider/model, for this run's server"),
          Flag.optional,
        ),
        agents: Flag.String("agents").pipe(
          Flag.withDescription(
            "Subagents for this run only, as a JSON object or a JSON file (max 64 KB); each needs a prompt. Use them with --agent or the task tool",
          ),
          Flag.optional,
        ),
        mode: Flag.Literals("mode", ["manual", "auto", "auto-all", "plan", "review"]).pipe(
          Flag.withDescription(
            "Permission mode of the session: manual asks only where a rule says ask (by default outside the project and for .env files), auto approves reads and searches, auto-all approves all that is not denied, plan only reads, review lets a small model decide",
          ),
          Flag.optional,
        ),
        maxTurns: Flag.Int("max-turns").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(1))),
          Flag.withDescription("Stop after this many model turns (exit code 5)"),
          Flag.optional,
        ),
        maxCost: Flag.Finite("max-cost").pipe(
          Flag.withDescription("Stop once this run has cost this many dollars (exit code 6)"),
          Flag.optional,
        ),
        timeout: Flag.Int("timeout").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
          Flag.withDescription("Stop the run after this many seconds, cleanly (exit code 7); 0 means no limit"),
          Flag.withDefault(0),
        ),
        outputSchema: Flag.String("output-schema").pipe(
          Flag.withDescription("JSON Schema (a file, or inline JSON) the final answer must match; the answer is printed as JSON"),
          Flag.optional,
        ),
        attach: Flag.String("attach").pipe(
          Flag.mapTryCatch(parseServerURL, () => "Expected an HTTP(S) server URL, for example http://localhost:4096"),
          Flag.withDescription("Run on a running server, for example http://localhost:4096, instead of a local one"),
          Flag.optional,
        ),
        password: Flag.String("password").pipe(
          Flag.withAlias("p"),
          Flag.withDescription("Server password. Prefer YUKIOSHI_SERVER_PASSWORD: a password typed here shows in the process list. Used for this run only, never logged"),
          Flag.optional,
        ),
        username: Flag.String("username").pipe(
          Flag.withAlias("u"),
          Flag.withDescription("Server user name (defaults to YUKIOSHI_SERVER_USERNAME or yukioshi)"),
          Flag.optional,
        ),
        dir: Flag.String("dir").pipe(
          Flag.withDescription("Directory to run in; on a remote server with --attach, a path on that server"),
          Flag.optional,
        ),
        port: Flag.Int("port").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 65_535 }))),
          Flag.withDescription("Port of the private local server (a free port when 0 or left out)"),
          Flag.optional,
        ),
        interactive: Flag.Boolean("interactive").pipe(
          Flag.withAlias("i"),
          Flag.withDescription("Run in the interactive mini interface, with the message as its first prompt"),
          Flag.withDefault(false),
        ),
        mini: Flag.Boolean("mini").pipe(Flag.withDefault(false), Flag.withHidden),
        replay: Flag.Boolean("replay").pipe(Flag.optional, Flag.withHidden),
        replayLimit: Flag.Int("replay-limit").pipe(Flag.optional, Flag.withHidden),
        demo: Flag.Boolean("demo").pipe(Flag.withDefault(false), Flag.withHidden),
        share: Flag.Boolean("share").pipe(
          Flag.withDescription("Share the session (not available in this build)"),
          Flag.withDefault(false),
        ),
        variant: Flag.String("variant").pipe(
          Flag.withDescription("Model variant, provider specific, for example high, max or minimal"),
          Flag.optional,
        ),
        command: Flag.String("command").pipe(
          Flag.withDescription("Slash command to run; the message becomes its arguments"),
          Flag.optional,
        ),
        ...PermissionParams,
      },
    }),
    Spec.make("batch", {
      description: "Run the prompts of a JSONL file one after another, each as one turn, with the flags and permissions of run",
      globalFlags: ServerFlags,
      params: {
        file: Argument.String("file").pipe(
          Argument.withDescription('JSONL file: one {"prompt": "..."} object per line; checked whole before the first prompt'),
        ),
        continue: Flag.Boolean("continue").pipe(
          Flag.withAlias("c"),
          Flag.withDescription("Continue the last session"),
          Flag.withDefault(false),
        ),
        session: Flag.String("session").pipe(
          Flag.withAlias("s"),
          Flag.withDescription("Session ID to continue, or to create if it does not exist"),
          Flag.optional,
        ),
        fork: Flag.Boolean("fork").pipe(
          Flag.withDescription("Fork the session before continuing"),
          Flag.withDefault(false),
        ),
        model: Flag.String("model").pipe(
          Flag.withAlias("m"),
          Flag.withDescription("Model to use in the format provider/model#variant"),
          Flag.optional,
        ),
        agent: Flag.String("agent").pipe(Flag.withDescription("Agent to use"), Flag.optional),
        format: Flag.Literals("format", ["default", "json"]).pipe(
          Flag.withDescription("Output format; json prints one JSON line per event"),
          Flag.withDefault("default"),
        ),
        archived: Flag.Boolean("archived").pipe(
          Flag.withDescription("Create the session archived so it stays out of session lists"),
          Flag.withDefault(false),
        ),
        thinking: Flag.Boolean("thinking").pipe(Flag.withDescription("Show thinking blocks"), Flag.withDefault(false)),
        mode: Flag.Literals("mode", ["manual", "auto", "auto-all", "plan", "review"]).pipe(
          Flag.withDescription(
            "Permission mode of the session: manual asks, auto approves reads and searches, auto-all approves all that is not denied, plan only reads, review lets a small model decide",
          ),
          Flag.optional,
        ),
        maxTurns: Flag.Int("max-turns").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(1))),
          Flag.withDescription("Stop each prompt after this many model turns (exit code 5)"),
          Flag.optional,
        ),
        maxCost: Flag.Finite("max-cost").pipe(
          Flag.withDescription("Stop the batch once its prompts have cost this many dollars in all (exit code 6)"),
          Flag.optional,
        ),
        timeout: Flag.Int("timeout").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
          Flag.withDescription("Stop each prompt after this many seconds, cleanly (exit code 7); 0 means no limit"),
          Flag.withDefault(0),
        ),
        dir: Flag.String("dir").pipe(
          Flag.withDescription("Directory to run in"),
          Flag.optional,
        ),
        ...VerifyParams,
        ...PermissionParams,
      },
    }),
    Spec.make("session", {
      description: "Manage sessions",
      globalFlags: ServerFlags,
      commands: [
        Spec.make("list", {
          description: "List top-level sessions in the current project, newest first",
          params: {
            maxCount: Flag.Int("max-count").pipe(
              Flag.withAlias("n"),
              Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(1))),
              Flag.withDescription("Limit to N most recent sessions (default: 100)"),
              Flag.optional,
            ),
            format: Flag.Literals("format", ["table", "json"]).pipe(
              Flag.withDescription("Output format"),
              Flag.withDefault("table"),
            ),
          },
        }),
        Spec.make("delete", {
          description: "Delete a session and its child sessions",
          params: {
            sessionID: Argument.String("sessionID").pipe(Argument.withDescription("Session ID to delete")),
          },
        }),
        Spec.make("export", {
          description: "Export session data as JSON",
          params: {
            session: Argument.String("session").pipe(
              Argument.withDescription("Session ID to export"),
              Argument.optional,
            ),
            sanitize: Flag.Boolean("sanitize").pipe(
              Flag.withDescription("Redact sensitive transcript and file data"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("import", {
          description: "Import session data from a JSON file, URL or Claude Code and Codex transcripts",
          params: {
            file: Argument.String("file").pipe(
              Argument.withDescription("JSON file, URL or .jsonl transcript to import"),
              Argument.optional,
            ),
            directory: Flag.String("directory").pipe(
              Flag.withDescription("Directory in which to import the session"),
              Flag.optional,
            ),
            from: Flag.Literals("from", ["claude", "codex"]).pipe(
              Flag.withDescription("Import the newest Claude Code or Codex conversation for --directory"),
              Flag.optional,
            ),
          },
        }),
      ],
    }),
    // Sign-ins for websites, kept in the OS keychain. Typed by the user only: the password is read hidden, never
    // from an argument, an environment variable or the transcript; the model has no command for this.
    Spec.make("browser", {
      description: "Manage the sign-ins the browser may fill on a website",
      commands: [
        Spec.make("login", {
          description: "Sign-ins per website (switched off in this version)",
          commands: [
            Spec.make("add", {
              description:
                "Save a sign-in for an origin (https, or http to this computer); the password is asked hidden",
              params: {
                origin: Argument.String("origin").pipe(
                  Argument.withDescription("Origin, e.g. https://shop.example or http://localhost:3000"),
                ),
              },
            }),
            Spec.make("list", {
              description: "List the origins that have a sign-in (no names or passwords)",
            }),
            Spec.make("remove", {
              description: "Remove the sign-in of an origin",
              params: {
                origin: Argument.String("origin").pipe(Argument.withDescription("Origin to forget")),
              },
            }),
          ],
        }),
      ],
    }),
    Spec.make("worktree", {
      description: "Create, list, locate, remove, or prune git worktrees for parallel sessions",
      globalFlags: ServerFlags,
      params: {
        action: Argument.Literals("action", ["new", "list", "path", "remove", "prune"]).pipe(
          Argument.withDescription("Create a worktree, list them, print one's path, remove one, or prune finished ones"),
        ),
        name: Argument.String("name").pipe(Argument.withDescription("Worktree name"), Argument.optional),
        yes: Flag.Boolean("yes").pipe(
          Flag.withDescription("Remove even with uncommitted changes or commits not on your current branch"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("service", {
      description: "Manage the background server",
      commands: [
        Spec.make("start", { description: "Start the background server" }),
        Spec.make("restart", { description: "Restart the background server" }),
        Spec.make("status", { description: "Show background server status" }),
        Spec.make("stop", { description: "Stop the background server" }),
        Spec.make("get", {
          description: "Get service configuration",
          params: {
            key: Argument.String("key").pipe(Argument.withDescription("Service setting or env"), Argument.optional),
            name: Argument.String("name").pipe(
              Argument.withDescription("Environment variable name"),
              Argument.optional,
            ),
          },
        }),
        Spec.make("set", {
          description: "Set service configuration",
          params: {
            key: Argument.String("key").pipe(Argument.withDescription("Service setting or env")),
            value: Argument.String("value").pipe(
              Argument.withDescription("Setting value or environment variable name"),
            ),
            nestedValue: Argument.String("env-value").pipe(
              Argument.withDescription("Environment variable value"),
              Argument.optional,
            ),
          },
        }),
        Spec.make("unset", {
          description: "Unset service configuration",
          params: {
            key: Argument.String("key").pipe(Argument.withDescription("Service setting or env")),
            name: Argument.String("name").pipe(
              Argument.withDescription("Environment variable name"),
              Argument.optional,
            ),
          },
        }),
      ],
    }),
    Spec.make("reload", {
      description: "Reload configuration",
      globalFlags: ServerFlags,
    }),
    Spec.make("machine", {
      description: "Manage remote machines",
      globalFlags: ServerFlags,
      commands: [
        Spec.make("add", {
          description: "Add a machine and print a one-time join string",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Name of the machine")),
            url: serverURLFlag("Use an external HTTP(S) server URL in the join string"),
            replace: Flag.Boolean("replace").pipe(
              Flag.withDescription("Replace the key of an already-paired machine"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("list", {
          description: "List machines",
        }),
        Spec.make("remove", {
          description: "Remove a machine",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Name of the machine")),
          },
        }),
        Spec.make("update", {
          description: "Update a machine's worker",
          params: {
            name: Argument.String("name").pipe(Argument.withDescription("Name of the machine"), Argument.optional),
            all: Flag.Boolean("all").pipe(Flag.withDescription("Update every online machine"), Flag.withDefault(false)),
            to: Flag.String("to").pipe(
              Flag.withDescription(
                "Worker version to update to, such as 0.2.0 (default: the one this server recommends)",
              ),
              Flag.optional,
            ),
            force: Flag.Boolean("force").pipe(
              Flag.withDescription("Stop running commands and port forwards instead of waiting for them"),
              Flag.withDefault(false),
            ),
            wait: Flag.Boolean("wait").pipe(
              Flag.withDescription("Wait until each machine reconnects on the new version"),
              Flag.withDefault(false),
            ),
          },
        }),
      ],
    }),
    Spec.make("pair", {
      description: "Print one-time links to connect a browser or app",
      params: {
        url: serverURLFlag("Use an external HTTP(S) server URL in pairing links"),
        remote: Flag.Boolean("remote").pipe(
          Flag.withDescription(
            "Pair through the OpenTunnel remote address, enabling remote access if needed (exposes the server to the internet)",
          ),
          Flag.withDefault(false),
        ),
        yes: Flag.Boolean("yes").pipe(
          Flag.withAlias("y"),
          Flag.withDescription(
            "Accept exposing the server to the internet when --remote enables remote access for the first time (required without an interactive terminal)",
          ),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("attach", {
      description: "Attach the terminal interface to a running server",
      params: {
        url: Argument.String("url").pipe(
          Argument.withDescription("Address of a running server, for example http://localhost:4096"),
        ),
        standalone: Standalone.flag,
        ...PermissionParams,
        continue: Flag.Boolean("continue").pipe(
          Flag.withAlias("c"),
          Flag.withDescription("Continue the last session"),
          Flag.withDefault(false),
        ),
        session: Flag.String("session").pipe(
          Flag.withAlias("s"),
          Flag.withDescription("Session ID to continue, or to create if it does not exist"),
          Flag.optional,
        ),
        fork: Flag.Boolean("fork").pipe(
          Flag.withDescription("Fork the session before continuing (needs --continue or --session)"),
          Flag.withDefault(false),
        ),
        password: Flag.String("password").pipe(
          Flag.withAlias("p"),
          Flag.withDescription("Server password. Prefer YUKIOSHI_SERVER_PASSWORD: a password typed here shows in the process list. Never logged"),
          Flag.optional,
        ),
        username: Flag.String("username").pipe(
          Flag.withAlias("u"),
          Flag.withDescription("Server user name (defaults to YUKIOSHI_SERVER_USERNAME or yukioshi)"),
          Flag.optional,
        ),
        dir: Flag.String("dir").pipe(
          Flag.withDescription("Directory to start in, on this machine"),
          Flag.optional,
        ),
        mini: Flag.Boolean("mini").pipe(
          Flag.withDescription("Start the minimal interactive interface"),
          Flag.withDefault(false),
        ),
        noReplay: Flag.Boolean("no-replay").pipe(
          Flag.withDescription("Do not replay the session history on resume (needs --mini)"),
          Flag.withDefault(false),
        ),
        replayLimit: Flag.Int("replay-limit").pipe(
          Flag.withDescription("Replay only the newest N messages (needs --mini)"),
          Flag.optional,
        ),
      },
    }),
    Spec.make("schedule", {
      description: "Manage scheduled tasks and recurring runs",
      commands: [
        Spec.make("add", {
          description: "Schedule a prompt to run on a recurring cron schedule (5 fields, local time)",
          params: {
            cron: Argument.String("cron").pipe(
              Argument.withDescription("5-field cron expression: minute hour day-of-month month day-of-week"),
              Argument.optional,
            ),
            prompt: Argument.String("prompt").pipe(Argument.withDescription("Prompt to run on schedule"), Argument.optional),
            blueprint: Flag.String("blueprint").pipe(
              Flag.withDescription("Add a ready-made task instead of a cron and prompt (see `schedule blueprints`)"),
              Flag.optional,
            ),
            name: Flag.String("name").pipe(Flag.withDescription("Display name for the scheduled task"), Flag.optional),
            dir: Flag.String("dir").pipe(
              Flag.withDescription("Directory to run in (defaults to the current directory)"),
              Flag.optional,
            ),
            model: Flag.String("model").pipe(Flag.withDescription("Model to run with (provider/model)"), Flag.optional),
            agent: Flag.String("agent").pipe(Flag.withDescription("Agent to run with"), Flag.optional),
            auto: Flag.Boolean("auto").pipe(
              Flag.withDescription("Approve permission requests during runs"),
              Flag.withDefault(false),
            ),
            review: Flag.Boolean("review").pipe(
              Flag.withDescription("Have a small model decide each action that is not low-risk"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("list", { description: "List all scheduled jobs" }),
        Spec.make("blueprints", {
          description: "List ready-made scheduled tasks; nothing is created until you add one with `schedule add --blueprint <id>`",
        }),
        Spec.make("remove", {
          description: "Remove a scheduled job",
          params: { id: Argument.String("id").pipe(Argument.withDescription("ID of the job to remove")) },
        }),
        Spec.make("run", {
          description: "Run a scheduled job immediately",
          globalFlags: ServerFlags,
          params: { id: Argument.String("id").pipe(Argument.withDescription("ID of the job to run")) },
        }),
        Spec.make("logs", {
          description: "Show the output of the most recent run of a scheduled job",
          params: { id: Argument.String("id").pipe(Argument.withDescription("ID of the job")) },
        }),
        Spec.make("enable", {
          description: "Enable a scheduled job",
          params: { id: Argument.String("id").pipe(Argument.withDescription("ID of the job to enable")) },
        }),
        Spec.make("disable", {
          description: "Disable a scheduled job",
          params: { id: Argument.String("id").pipe(Argument.withDescription("ID of the job to disable")) },
        }),
      ],
    }),
    Spec.make("checkpoint", {
      description: "List, show, restore and prune the git checkpoints saved for each turn of this folder",
      commands: [
        Spec.make("list", {
          description: "List checkpoints, newest first",
          params: {
            session: Flag.String("session").pipe(
              Flag.withDescription("Only the checkpoints of this session"),
              Flag.optional,
            ),
          },
        }),
        Spec.make("show", {
          description: "Show the files and diff of one checkpoint",
          params: { id: Argument.String("id").pipe(Argument.withDescription("Checkpoint id, at least 7 characters")) },
        }),
        Spec.make("restore", {
          description: "Restore the files to a checkpoint, saving a safety checkpoint first",
          params: {
            id: Argument.String("id").pipe(Argument.withDescription("Checkpoint id, at least 7 characters")),
            yes: Flag.Boolean("yes").pipe(
              Flag.withDescription("Restore even when there are unsaved changes"),
              Flag.withDefault(false),
            ),
          },
        }),
        Spec.make("prune", {
          description: "Delete the checkpoint refs whose last checkpoint is older than a number of days",
          params: {
            days: Flag.Int("days").pipe(
              Flag.withDescription("Delete checkpoints older than this many days"),
              Flag.withSchema(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
              Flag.withDefault(30),
            ),
            olderThan: Flag.String("older-than").pipe(
              Flag.withDescription("Delete refs older than this age (30d, 12h or 90m); replaces --days"),
              Flag.optional,
            ),
          },
        }),
      ],
    }),
    Spec.make("export", {
      description: "Export session data as JSON (alias of session export)",
      globalFlags: ServerFlags,
      params: {
        session: Argument.String("session").pipe(
          Argument.withDescription("Session ID to export"),
          Argument.optional,
        ),
        sanitize: Flag.Boolean("sanitize").pipe(
          Flag.withDescription("Redact sensitive transcript and file data"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("import", {
      description: "Import session data from a JSON file, URL or Claude Code and Codex transcripts (alias of session import)",
      globalFlags: ServerFlags,
      params: {
        file: Argument.String("file").pipe(
          Argument.withDescription("JSON file, URL or .jsonl transcript to import"),
          Argument.optional,
        ),
        directory: Flag.String("directory").pipe(
          Flag.withDescription("Directory in which to import the session"),
          Flag.optional,
        ),
        from: Flag.Literals("from", ["claude", "codex"]).pipe(
          Flag.withDescription("Import the newest Claude Code or Codex conversation for --directory"),
          Flag.optional,
        ),
      },
    }),
    Spec.make("undo", {
      description: "Revert the files changed by the last turn of this folder",
      params: {
        session: Flag.String("session").pipe(
          Flag.withDescription("Undo the last turn of this session only"),
          Flag.optional,
        ),
      },
    }),
    Spec.make("tasks", {
      description: "List the background shell commands and subagents of a session, running or finished and not yet read",
      params: {
        all: Flag.Boolean("all").pipe(Flag.withDescription("List every session, with its id and folder")),
        session: Flag.String("session").pipe(
          Flag.withDescription("Session to list (default: the latest session of this folder)"),
          Flag.optional,
        ),
        format: Flag.Literals("format", ["text", "json"]).pipe(
          Flag.withDescription("Output format"),
          Flag.withDefault("text"),
        ),
      },
    }),
    Spec.make("indexing", {
      description: "Show the state of the codebase index that code_search uses, without starting it",
      params: {
        format: Flag.Literals("format", ["text", "json"]).pipe(
          Flag.withDescription("Output format"),
          Flag.withDefault("text"),
        ),
      },
    }),
    Spec.make("pr", {
      description: "Check out a GitHub pull request branch with gh, then start YukiOshi in it",
      params: {
        number: Argument.String("number").pipe(Argument.withDescription("Pull request number to check out")),
      },
    }),
    Spec.make("watch", {
      description: "Watch files for comments ending in AI! (do it) or AI? (answer it) and run the agent on them",
      params: {
        dir: Argument.String("dir").pipe(
          Argument.withDescription("Folder inside the repository to watch (defaults to the current directory)"),
          Argument.optional,
        ),
        mode: Flag.Literals("mode", ["review", "plan", "auto"]).pipe(
          Flag.withDescription("Permission mode for the runs"),
          Flag.withDefault("review"),
        ),
        model: Flag.String("model").pipe(
          Flag.withAlias("m"),
          Flag.withDescription("Model to use in the format provider/model"),
          Flag.optional,
        ),
        dryRun: Flag.Boolean("dry-run").pipe(
          Flag.withDescription("Print what would run and run nothing"),
          Flag.withDefault(false),
        ),
        once: Flag.Boolean("once").pipe(
          Flag.withDescription("Exit after the first trigger has been handled"),
          Flag.withDefault(false),
        ),
      },
    }),
    Spec.make("generate", {
      description: "Print the OpenAPI document of the running server with a code sample per operation",
      globalFlags: ServerFlags,
    }),
    Spec.make("serve", {
      description: "Start the v2 API and web server",
      params: {
        hostname: Flag.String("hostname").pipe(Flag.optional),
        port: Flag.Int("port").pipe(
          Flag.withSchema(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 65_535 }))),
          Flag.optional,
        ),
        cors: Flag.String("cors").pipe(
          Flag.withSchema(Schema.NonEmptyString),
          Flag.withDescription("Additional allowed CORS origin (repeat for multiple origins)"),
          Flag.atLeast(0),
        ),
        mdns: Flag.Boolean("mdns").pipe(
          Flag.withDescription("Announce the server in the local network (listens on 0.0.0.0 unless --hostname is set)"),
          Flag.withDefault(false),
        ),
        "mdns-domain": Flag.String("mdns-domain").pipe(
          Flag.withDescription("Domain name of the mDNS announcement (default: yukioshi.local)"),
          Flag.optional,
        ),
        service: Flag.Boolean("service").pipe(Flag.withDefault(false)),
        stdio: Flag.Boolean("stdio").pipe(Flag.withDefault(false)),
      },
    }),
  ],
})

export const Commands = Root
