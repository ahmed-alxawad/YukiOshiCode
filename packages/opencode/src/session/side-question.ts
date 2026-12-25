import { Schema, Effect } from "effect"
import * as Stream from "effect/Stream"
import { LLMEvent } from "@yukioshi/llm"
import type { ProviderV2 } from "@yukioshi/core/provider"
import type { ModelV2 } from "@yukioshi/core/model"
import { Redact } from "@yukioshi/core/redact"
import type { Agent } from "@/agent/agent"
import { Budget } from "@/budget"
import { Config } from "@/config/config"
import { Provider } from "@/provider/provider"
import { LLM } from "@/session/llm"
import { MessageV2 } from "@/session/message-v2"
import { serializeConversation } from "@/session/compaction"
import { MessageID, SessionID } from "@/session/schema"

export class SideQuestionError extends Schema.TaggedErrorClass<SideQuestionError>()("SessionSideQuestionError", {
  message: Schema.String,
}) {}

// The answer is shown to the user only. The side session has a fresh ID, so nothing it does is stored
// in the real session, and it offers no tools, so the model cannot act on the question.
export const SIDE_QUESTION_SYSTEM = [
  "Answer the side question using the conversation above.",
  "No tools are available: do not call tools or describe calls you would make.",
  "Your answer is shown to the user only and is not part of the conversation.",
].join(" ")

const SIDE_QUESTION_AGENT: Agent.Info = {
  name: "side-question",
  mode: "primary",
  permission: [],
  options: {},
  native: true,
  prompt: "",
}

export function cleanQuestion(question: string): string | undefined {
  return question.trim() || undefined
}

export function cleanAnswer(answer: string): string | undefined {
  return answer.trim() || undefined
}

export function sideQuestionText(input: { conversation: string; question: string }): string {
  return [
    "Conversation so far:",
    input.conversation || "(no messages yet)",
    "",
    "Side question:",
    input.question,
  ].join("\n")
}

export const ask = Effect.fn("SessionSideQuestion.ask")(function* (input: {
  sessionID: SessionID
  question: string
  model: { providerID: ProviderV2.ID; modelID: ModelV2.ID }
}) {
  const question = cleanQuestion(input.question)
  if (!question) return yield* new SideQuestionError({ message: "Type a question first." })

  const llm = yield* LLM.Service
  const provider = yield* Provider.Service
  const budget = yield* Budget.Service
  const config = yield* Config.Service

  const decision = yield* budget.check(input.sessionID)
  if (!decision.allowed) {
    return yield* new SideQuestionError({ message: decision.exceeded ?? "The spending limit has been reached." })
  }

  const msgs = yield* MessageV2.filterCompactedEffect(input.sessionID)
  const model = yield* provider.getModel(input.model.providerID, input.model.modelID)

  const cfg = yield* config.get()
  const conversation = serializeConversation(msgs, cfg.redact)
  const prompt = sideQuestionText({ conversation, question: Redact.mask(question, cfg.redact) })

  const sideSessionID = SessionID.descending()
  const answer = yield* llm
    .stream({
      agent: SIDE_QUESTION_AGENT,
      user: {
        id: MessageID.ascending(),
        sessionID: sideSessionID,
        role: "user",
        time: { created: Date.now() },
        agent: SIDE_QUESTION_AGENT.name,
        model: { providerID: model.providerID, modelID: model.id },
      },
      system: [SIDE_QUESTION_SYSTEM],
      tools: {},
      model,
      sessionID: sideSessionID,
      retries: 2,
      messages: [{ role: "user", content: prompt }],
    })
    .pipe(
      Stream.filter(LLMEvent.is.textDelta),
      Stream.map((event) => event.text),
      Stream.mkString,
      Effect.catchCause((cause) =>
        Effect.logWarning("side question failed", { sessionID: input.sessionID, cause }).pipe(
          Effect.andThen(Effect.fail(new SideQuestionError({ message: "The model did not answer. Check the connection and try again." }))),
        ),
      ),
    )

  const text = cleanAnswer(answer)
  if (!text) return yield* new SideQuestionError({ message: "The model gave no answer. Try again." })
  return text
})

export * as SessionSideQuestion from "./side-question"
