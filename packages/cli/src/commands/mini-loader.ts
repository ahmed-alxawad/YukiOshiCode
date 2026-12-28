// `run --interactive` starts Mini. The run handler reaches Mini through this slot, which the entry point fills, so
// the one-off run's build never contains the Mini interface.
export type MiniModule = typeof import("./handlers/mini")

let loader: (() => Promise<MiniModule>) | undefined

export function registerMiniLoader(next: () => Promise<MiniModule>) {
  loader = next
}

export function loadMini(): Promise<MiniModule> {
  if (!loader) throw new Error("The Mini loader is not registered")
  return loader()
}
