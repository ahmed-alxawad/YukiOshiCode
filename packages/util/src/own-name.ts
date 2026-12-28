export * as OwnName from "./own-name.js"

/**
 * YukiOshi's ids began with "opencode" up to 0.5.1. Settings, permission rules and automations written then still use
 * those names, so they are read as the current ones.
 */
export const current = (id: string) => id.replace(/^opencode(?=[._*])/, "yukioshi")

/** The same for the tools a Code Mode program calls. */
export const currentProgram = (code: string) => code.replace(/\btools\.opencode\b/g, "tools.yukioshi")

/** The id a plugin's stored data is kept under: the first one it had, so nothing has to be moved. */
export const stored = (pluginID: string) => pluginID.replace(/^yukioshi\./, "opencode.")
