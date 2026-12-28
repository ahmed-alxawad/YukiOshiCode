import { expect, test } from "bun:test"
import { isSelected, selectedName } from "../src/provider-selection"

test("the connection picker shows the selected providers with their names", () => {
  expect(isSelected("anthropic")).toBe(true)
  expect(selectedName("xai")).toBe("Grok (xAI)")
  expect(selectedName("kimi-for-coding")).toBe("Kimi")
})

test("providers outside the selection are not listed, and object keys are not selected", () => {
  expect(isSelected("mistral")).toBe(false)
  expect(isSelected("toString")).toBe(false)
  expect(selectedName("mistral")).toBeUndefined()
})
