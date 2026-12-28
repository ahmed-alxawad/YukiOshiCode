import { describe, expect, test } from "bun:test"
import { cleanShellConfig, isYukiOshiPathLine } from "../src/commands/handlers/uninstall"

describe("uninstall removes the PATH lines it added", () => {
  test("recognises bash, zsh, fish and legacy YukiOshi forms", () => {
    expect(isYukiOshiPathLine("export PATH=/home/user/.yukioshi/bin:$PATH")).toBe(true)
    expect(isYukiOshiPathLine("fish_add_path /home/user/.yukioshi/bin")).toBe(true)
    expect(isYukiOshiPathLine("set -U fish_user_paths $HOME/.yukioshi/bin $fish_user_paths")).toBe(true)
    expect(isYukiOshiPathLine("set -gx PATH $HOME/.opencode/bin $PATH")).toBe(true)
    expect(isYukiOshiPathLine('export PATH="$HOME/.opencode/bin:$PATH"')).toBe(true)
    expect(isYukiOshiPathLine("export PATH=/usr/local/bin:$PATH")).toBe(false)
    expect(isYukiOshiPathLine("fish_add_path /opt/homebrew/bin")).toBe(false)
    expect(isYukiOshiPathLine('echo "visit the .yukioshi folder"')).toBe(false)
  })

  test("cleanShellConfig removes the entries and their comment, and keeps the rest", () => {
    const content = [
      "alias ll='ls -l'",
      "# yukioshi",
      "export PATH=/home/user/.yukioshi/bin:$PATH",
      "export PATH=/home/user/.opencode/bin:$PATH",
      "export EDITOR=vim",
      "",
    ].join("\n")
    expect(cleanShellConfig(content)).toBe(["alias ll='ls -l'", "export EDITOR=vim", ""].join("\n"))
  })
})
