/**
 * Without `bun:ffi` (the Node build) the kernel cannot be asked for the folder, and `%SystemRoot%` is not trusted, so
 * Windows' default directory is assumed. The same fallback is used for the registry helper in core's config/host.ts.
 */
export const windowsDirectory = () => "C:\\Windows"
