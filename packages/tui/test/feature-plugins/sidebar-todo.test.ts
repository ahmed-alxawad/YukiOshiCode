import { expect, test } from "bun:test"
import { toggleTodoView } from "../../src/feature-plugins/sidebar/todo"

test("/todo flips the saved open state each time and back again", () => {
  const view = { open: true }
  toggleTodoView(view)
  expect(view.open).toBe(false)
  toggleTodoView(view)
  expect(view.open).toBe(true)
})
