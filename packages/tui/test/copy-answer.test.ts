import { expect, test } from "bun:test"
import { copyAnswerIndex } from "../src/routes/session/copy-answer"

test("/copy without a number takes the latest answer", () => {
  expect(copyAnswerIndex(undefined)).toBe(1)
  expect(copyAnswerIndex("")).toBe(1)
  expect(copyAnswerIndex("   ")).toBe(1)
})

test("/copy N counts back from the latest answer", () => {
  expect(copyAnswerIndex("1")).toBe(1)
  expect(copyAnswerIndex(" 3 ")).toBe(3)
  expect(copyAnswerIndex("12")).toBe(12)
})

test("/copy rejects anything that is not a positive whole number", () => {
  for (const input of ["0", "-1", "1.5", "two", "2 3", "1e2", "00"]) expect(copyAnswerIndex(input)).toBeUndefined()
})
