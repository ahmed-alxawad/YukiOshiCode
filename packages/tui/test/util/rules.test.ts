import { expect, test } from "bun:test"
import { ruleSentence, rulesView } from "../../src/util/rules"

test("states each rule in plain words and marks deny rules", () => {
  expect(ruleSentence({ action: "shell", resource: "rm *", effect: "ask" })).toBe(
    "shell: ask before commands starting with rm",
  )
  expect(ruleSentence({ action: "shell", resource: "git status", effect: "allow" })).toBe(
    "shell: allow the command git status",
  )
  expect(ruleSentence({ action: "shell", resource: "rm -rf *", effect: "deny" })).toBe(
    "shell: DENY commands starting with rm -rf",
  )
  expect(ruleSentence({ action: "edit", resource: "*", effect: "ask" })).toBe("edit: ask before anything")
  expect(ruleSentence({ action: "shell", resource: "*", effect: "ask" })).toBe("shell: ask before any command")
})

test("escapes control characters from configured text", () => {
  expect(ruleSentence({ action: "read", resource: "a\u001b[2Jb", effect: "allow" })).not.toContain("\u001b")
})

test("lists rules by source and says when none are set", () => {
  const view = rulesView({
    mode: "manual",
    sources: [
      { label: "Config /p/yukioshi.json", rules: [{ action: "shell", resource: "rm *", effect: "deny" }] },
      { label: "Agent build", rules: [] },
    ],
  })
  expect(view).toContain("Mode: manual")
  expect(view).toContain("Config /p/yukioshi.json\n  shell: DENY commands starting with rm")
  expect(view).not.toContain("Agent build")
  expect(view).toContain("Read only")
  expect(rulesView({ mode: "auto", sources: [] })).toContain("No permission rules are set")
})

test("states browser control rules as browser rules about sites", () => {
  expect(ruleSentence({ action: "browser_control", resource: "open:example.com:443", effect: "ask" })).toBe(
    "browser: ask before opening example.com",
  )
  expect(ruleSentence({ action: "browser_control", resource: "open:evil.test:443", effect: "deny" })).toBe(
    "browser: DENY opening evil.test",
  )
  expect(ruleSentence({ action: "browser_control", resource: "look:*", effect: "allow" })).toBe(
    "browser: allow reading any site",
  )
  expect(ruleSentence({ action: "browser_control", resource: "click", effect: "ask" })).toBe("browser: ask before click")
  expect(ruleSentence({ action: "browser_control", resource: "*", effect: "ask" })).toBe("browser: ask before anything")
})
