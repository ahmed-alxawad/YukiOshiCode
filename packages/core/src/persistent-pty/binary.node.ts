export const available = true

export async function resolveBinary() {
  return process.env.YUKIOSHI_PTY_BIN || "opencode-pty"
}
