/**
 * `--pure` (`YUKIOSHI_PURE=1`): run without external plugins. It is read from the environment so that the private
 * server a command starts, and the terminal screen's own plugin loader, see the same choice.
 */
export function pureMode() {
  return ["1", "true"].includes(process.env.YUKIOSHI_PURE?.toLowerCase() ?? "")
}
