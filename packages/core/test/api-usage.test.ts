import { describe, expect, test } from "bun:test"
import {
  billingOf,
  costOf,
  stepBilling,
  formatUsd,
  jobRow,
  startOfMonth,
  startOfWeek,
  summarize,
  type Price,
  type UsageRow,
} from "@yukioshi/core/api-usage"

const now = new Date(2026, 11, 27, 18, 30).getTime() // Sunday
const day = 24 * 60 * 60 * 1_000
const price: Price = { input: 1, output: 4, cacheRead: 0.1, cacheWrite: 1.25 }
const tokens = { input: 1_000_000, output: 0, reasoning: 0, cacheRead: 0, cacheWrite: 0 }

function row(overrides: Partial<UsageRow> & { id: string }): UsageRow {
  return {
    time: now,
    providerID: "anthropic",
    modelID: "sonnet",
    billing: "api",
    tokens,
    ...overrides,
  }
}

const prices = (providerID: string, modelID: string | null) =>
  providerID === "anthropic" && modelID === "sonnet" ? price : undefined

describe("API usage periods", () => {
  test("today, the week from Monday, and the month start at local midnight", () => {
    expect(startOfMonth(now)).toBe(new Date(2026, 11, 1).getTime())
    expect(startOfWeek(now)).toBe(new Date(2026, 11, 21).getTime())
    expect(startOfWeek(new Date(2026, 11, 21, 8).getTime())).toBe(new Date(2026, 11, 21).getTime())
  })

  test("sums each period separately and counts a row once by id", () => {
    const rows = [
      row({ id: "a" }),
      row({ id: "a" }),
      row({ id: "b", time: now - 2 * day }),
      row({ id: "c", time: now - 10 * day }),
      row({ id: "d", time: new Date(2026, 10, 30).getTime() }),
    ]
    const summary = summarize(rows, now, prices)
    expect(summary.today.rows).toBe(1)
    expect(summary.week.rows).toBe(2)
    expect(summary.month.rows).toBe(3)
    expect(summary.month.input).toBe(3_000_000)
  })

  test("subscription and unknown-billing usage is never counted as API", () => {
    const summary = summarize(
      [
        row({ id: "sub", billing: "subscription" }),
        row({ id: "unk", billing: "unknown" }),
        row({ id: "api" }),
      ],
      now,
      prices,
    )
    expect(summary.today.rows).toBe(1)
    expect(summary.skipped).toEqual({ subscription: 1, unknown: 1 })
  })
})

describe("API usage cost", () => {
  test("a reported cost beats the catalog, and a reported zero is kept", () => {
    expect(costOf(row({ id: "x", reportedCost: 0.5 }), price)).toEqual({ usd: 0.5, source: "provider" })
    expect(costOf(row({ id: "y", reportedCost: 0 }), price)).toEqual({ usd: 0, source: "provider" })
  })

  test("a row without a reported cost is estimated from the catalog, including output and reasoning", () => {
    const usage = { input: 1_000_000, output: 500_000, reasoning: 500_000, cacheRead: 1_000_000, cacheWrite: 0 }
    expect(costOf(row({ id: "z", tokens: usage }), price)).toEqual({ usd: 1 + 4 + 0.1, source: "estimate" })
  })

  test("a missing price is unknown, never zero, and marks the bucket", () => {
    const summary = summarize([row({ id: "p", providerID: "newco", modelID: "m1" })], now, prices)
    expect(summary.today.cost).toBeNull()
    expect(summary.today.costSource).toBe("unknown")
    expect(summary.today.models[0]).toMatchObject({ providerID: "newco", modelID: "m1", cost: null })
  })

  test("a bucket mixing reported and estimated costs is an estimate, and a known price sums", () => {
    const summary = summarize(
      [row({ id: "e", reportedCost: 0.25 }), row({ id: "f" })],
      now,
      prices,
    )
    expect(summary.today.cost).toBeCloseTo(1.25)
    expect(summary.today.costSource).toBe("estimate")
  })

  test("models are listed per provider and model, most spent first", () => {
    const summary = summarize(
      [
        row({ id: "1", modelID: "cheap", reportedCost: 0.1 }),
        row({ id: "2", modelID: "dear", reportedCost: 3 }),
        row({ id: "3", modelID: "mystery", providerID: "newco" }),
      ],
      now,
      prices,
    )
    expect(summary.today.models.map((model) => model.modelID)).toEqual(["dear", "cheap", "mystery"])
  })
})

describe("jobs and credentials", () => {
  test("a delegated job becomes a row with its billing and reported cost", () => {
    const job = jobRow({
      id: "j1",
      agent: "codex",
      model: "gpt-5",
      updated: now,
      billing: "api",
      tokens: { input: 10, output: 5, cache_read: 2, cache_write: 0, cost_usd: 0.02 },
    })
    expect(job).toMatchObject({ id: "job:j1", providerID: "codex", modelID: "gpt-5", billing: "api" })
    expect(summarize([job], now, () => undefined).today.cost).toBeCloseTo(0.02)
  })

  test("a job without a billing field is unknown and left out", () => {
    const job = jobRow({ id: "j2", agent: "claude", model: null, updated: now, tokens: { input: 1, output: 1, cache_read: 0, cache_write: 0, cost_usd: null } })
    expect(summarize([job], now, () => undefined).today.rows).toBe(0)
  })

  test("only a stored API key is API billing", () => {
    expect(billingOf("key")).toBe("api")
    expect(billingOf("oauth")).toBe("subscription")
    expect(billingOf("external")).toBe("unknown")
    expect(billingOf(undefined)).toBe("unknown")
  })
})

test("formats dollars, unknown and tiny amounts", () => {
  expect(formatUsd(0.84)).toBe("$0.84")
  expect(formatUsd(0.0031)).toBe("<$0.01")
  expect(formatUsd(0)).toBe("$0.00")
  expect(formatUsd(null)).toBe("unknown")
})

describe("billing of a step", () => {
  test("a stored key is API, a stored sign-in is a plan, and an unreadable external source is unknown", () => {
    expect(stepBilling({ credential: "key", configuredKey: false })).toBe("api")
    expect(stepBilling({ credential: "oauth", configuredKey: true })).toBe("subscription")
    expect(stepBilling({ credential: "external", configuredKey: false })).toBe("unknown")
  })

  test("a step with no stored credential but an environment key connection is API", () => {
    expect(stepBilling({ connection: "env", configuredKey: false })).toBe("api")
  })

  test("a configured apiKey in settings counts as API when no stored credential served the step", () => {
    expect(stepBilling({ configuredKey: true })).toBe("api")
  })

  test("no recorded credential, no key and no environment key is unknown, never guessed", () => {
    expect(stepBilling({ configuredKey: false })).toBe("unknown")
    expect(stepBilling({ connection: "credential", configuredKey: false })).toBe("unknown")
  })
})
