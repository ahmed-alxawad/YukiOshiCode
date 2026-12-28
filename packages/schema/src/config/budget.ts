export * as ConfigBudget from "./budget.js"

import { Schema } from "effect"
import { NonNegativeInt, optional } from "../schema.js"

const Amount = Schema.Number.check(Schema.isGreaterThanOrEqualTo(0))

export class Tokens extends Schema.Class<Tokens>("Config.BudgetTokens")({
  session: NonNegativeInt.pipe(optional).annotate({ description: "Maximum tokens for one session and its subagents" }),
  daily: NonNegativeInt.pipe(optional).annotate({ description: "Maximum tokens across sessions today" }),
  monthly: NonNegativeInt.pipe(optional).annotate({ description: "Maximum tokens across sessions this month" }),
}) {}

/** Spending caps. At 80 percent the user sees a warning; at 100 percent new turns are refused. Limits can only be tightened by a project. */
export class Info extends Schema.Class<Info>("Config.Budget")({
  session: Amount.pipe(optional).annotate({ description: "Maximum dollar cost for one session" }),
  daily: Amount.pipe(optional).annotate({ description: "Maximum dollar cost across sessions today" }),
  monthly: Amount.pipe(optional).annotate({ description: "Maximum dollar cost across sessions this month" }),
  tokens: Tokens.pipe(optional).annotate({ description: "Token limits for providers without usable prices" }),
}) {}
