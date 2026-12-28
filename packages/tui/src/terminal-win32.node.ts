// The Windows console guard needs bun:ffi, which only the Bun build has. Under Node the console keeps its
// default input mode, so these are no-ops.
export function win32DisableProcessedInput() {}

export function win32FlushInputBuffer() {}

export function win32InstallCtrlCGuard(): (() => void) | undefined {
  return undefined
}
