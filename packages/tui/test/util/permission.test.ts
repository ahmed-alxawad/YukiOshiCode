import { expect, test } from "bun:test"
import { permissionPresentation } from "../../src/util/permission"

test("preserves permission roots and self-contained metadata", () => {
  expect(permissionPresentation({ action: "external_directory", resources: ["/*"] }).title).toBe(
    "Access external directory /",
  )
  expect(permissionPresentation({ action: "external_directory", resources: ["C:/*"] }).title).toBe(
    "Access external directory C:/",
  )
  expect(
    permissionPresentation({ action: "webfetch", resources: [], metadata: { url: "https://example.com" } }),
  ).toMatchObject({
    title: "WebFetch https://example.com",
    lines: ["URL: https://example.com"],
  })
  expect(permissionPresentation({ action: "websearch", resources: [], metadata: { query: "releases" } })).toMatchObject(
    {
      title: 'Web Search "releases"',
      lines: ["Query: releases"],
    },
  )
  expect(
    permissionPresentation({
      action: "artifact_publish",
      resources: ["console:opencode.ai:org_1:private"],
      metadata: {
        title: "Report",
        provider: "console",
        destination: "console:opencode.ai:org_1",
        visibility: "private",
      },
    }),
  ).toMatchObject({ title: 'Publish "Report" to console:opencode.ai:org_1 (private)', lines: [] })
})

test("gives the reason a permission is asked only when the client knows it", () => {
  expect(
    permissionPresentation({ action: "shell", resources: [], input: { command: "rm x" }, message: "Blocked by a rule." }),
  ).toMatchObject({ reason: "Blocked by a rule." })
  expect(
    permissionPresentation({ action: "sandbox_escape", resources: [], metadata: {} }).reason,
  ).toBe("It leaves the sandbox.")
  expect(permissionPresentation({ action: "read", resources: ["a"], input: { path: "a" } }).reason).toBeUndefined()
  expect(
    permissionPresentation({ action: "shell", resources: [], message: "line one\nline two\u0007" }).reason,
  ).toBe("line one")
})

test("reads browser control questions in plain words", () => {
  const browser = (resources: string[], metadata?: Record<string, unknown>) =>
    permissionPresentation({ action: "browser_control", resources, metadata })
  expect(browser(["open:example.com:443"]).title).toBe("Browser: open example.com")
  expect(browser(["open:[::1]:8080"]).title).toBe("Browser: open [::1]:8080")
  expect(browser(["look:example.com"]).title).toBe("Browser: read example.com")
  expect(browser(["look:*"]).title).toBe("Browser: read any site")
  expect(browser(["sign-in:https://example.com"]).title).toBe("Browser: sign in on https://example.com")
  expect(browser(["handoff"]).title).toBe("Browser: hand the browser to you")
  expect(browser(["click"], { preview: 'click {"ref":"@e3"}' })).toMatchObject({
    title: "Browser: click",
    lines: ['click {"ref":"@e3"}'],
  })
  expect(browser(["handoff"], { always_ask: true }).reason).toBe("This action always asks first.")
})

test("a shell command that must leave the sandbox shows the command, not only the tool name", () => {
  const command = "npm publish --access restricted --tag release-candidate --registry https://registry.example.invalid/"
  const presentation = permissionPresentation({
    action: "sandbox_escape",
    resources: [],
    input: { command, outside_sandbox: "the registry is reached only from outside the sandbox" },
  })
  expect(presentation.lines).toEqual([`$ ${command}`])
  expect(presentation.title).not.toContain("Call tool")
})
