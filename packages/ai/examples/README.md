# Examples

Small runnable programs for every public API of `@yukioshi/ai`, with the Promise version (`<name>.ts`) next to the
Effect version (`<name>.effect.ts`) wherever the API exists on both entry points. They import only public paths
(`@yukioshi/ai`, `@yukioshi/ai/effect`, `@yukioshi/ai/providers`, `@yukioshi/ai/apis`, `@yukioshi/ai/testing`).

| Topic                    | Examples                                                                                                                                                                             |
| ------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| [basics](basics)         | `text`, `generate`, `stream` and `collect`, conversations, finish reasons, raw events, the message model                                                                             |
| [tools](tools)           | `ai.loop`, tool calls you run yourself, Zod / Valibot / JSON Schema tools, freeform tools, async tools                                                                               |
| [media](media)           | images (and previews, and jobs), speech, transcription (and jobs), video (polled, streamed, jobs), embeddings, decisions, `Media` inputs and asset helpers, media `request` builders |
| [providers](providers)   | built-in providers and package paths, every provider and wire API, `Provider.make`, custom `Api.make`                                                                                |
| [errors](errors)         | the `reason` union, `isRetryable`, `retryAfterMs` and retries, incomplete answers                                                                                                    |
| [http](http)             | client and per-call middleware, timeouts in milliseconds and `Duration`s, `native` options, `http` overlays                                                                          |
| [websocket](websocket)   | a WebSocket pool with `closeIdleAfter` behind `AI.make({ webSocket })` / `WebSocket.Service`                                                                                         |
| [compaction](compaction) | `ai.compact` with the endpoint and the streamed checkpoint                                                                                                                           |
| [testing](testing)       | `TestLLM`, `TestAI` and `compileRequest`; a fake `fetch` for the Promise API                                                                                                         |

[`tutorial.ts`](tutorial.ts) is a longer walkthrough of the Effect API (`bun examples/tutorial.ts <example>`).

## Running

Each file runs on its own with the provider's key in the environment:

```sh
OPENAI_API_KEY=... bun examples/basics/text.ts
OPENAI_API_KEY=... bun examples/basics/text.effect.ts
```

## How they run in tests

[`test/examples.test.ts`](../test/examples.test.ts) runs every example offline against recorded HTTP and WebSocket
traffic in `test/fixtures/recordings/examples/<topic>/<name>.json`. The examples take their transport from one place:

- A Promise example exports `main(fetch?)` and builds its client with `const ai = AI.make({ fetch })`. With no
  argument that is the default `ai`; the test passes a `fetch` that answers from the cassette. The WebSocket example
  also takes a `connector`.
- An Effect example exports `program`, which needs `AI.Service`, and runs it with `AI.layerFetch` when started
  directly. The test provides `AI.layerWith(<recorded HttpClient>)` instead. An example that builds its own services
  exports `layer(base)` too.

The Promise and Effect versions of an example share one cassette, so they must send the same requests. Without a
cassette, and outside CI, the test records one live with the key from the environment. Media and transcription jobs
replay copies of `xai-video` and `assemblyai-transcription` recordings with the running polls dropped, so replay never
waits between polls; `errors/retry` starts with a hand-written 429.

## Snippets for docs

Mark the part of an example docs should show with `// #region <id>` and `// #endregion`; regions with the same id in
one file join, so a snippet can include the imports. Then:

- `bun script/examples.ts snippets` prints every region as JSON, keyed `<topic>/<file>#<id>` with its file and code,
  for the docs site to read.
- A block in `README.md` preceded by `<!-- example: <topic>/<file>#<id> -->` is that region;
  `bun script/examples.ts readme` refreshes them and the test fails when one is stale.

## Parity with `yukioshi-ai` (Rust)

Every Promise example here has a Rust twin in `packages/ai-rs/crates/yukioshi-ai/examples/<topic>_<name>.rs` with the
same `#region` ids and shared cassettes. Intentional differences:

- **TypeScript-only:** `testing/test-ai.effect.ts`, `testing/test-llm.effect.ts` (Effect-only test doubles), and
  `tutorial.ts` (interactive Effect walkthrough).
- **Rust-only:** 14 provider-focused examples (`providers_alibaba.rs`, `providers_amazon_bedrock.rs`,
  `providers_anthropic.rs`, `providers_anthropic_cache.rs`, `providers_anthropic_compatible.rs`,
  `providers_anthropic_pdf.rs`, `providers_azure.rs`, `providers_google.rs`, `providers_google_vertex.rs`,
  `providers_meta.rs`, `providers_minimax.rs`, `providers_moonshot.rs`, `providers_tier1_fleet.rs`, and
  `providers_zai.rs`) demonstrating typed Rust provider handles and per-provider option structs.

## Every export

Generated by `bun script/examples.ts audit` from the runtime exports of each public entry point and the methods of each
`ai`; type-only exports aren't listed. `bun script/examples.ts unused` prints the ones no example uses.

<!-- prettier-ignore-start -->
<!-- audit -->
| Export | Entry points | Promise examples | Effect examples | Coverage |
| --- | --- | --- | --- | --- |
| `AI` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/conversation](basics/conversation.ts), [basics/generate](basics/generate.ts), [basics/outcomes](basics/outcomes.ts) and 36 more | [basics/conversation](basics/conversation.effect.ts), [basics/generate](basics/generate.effect.ts), [basics/messages](basics/messages.effect.ts) and 37 more | both |
| `AIError` | `@yukioshi/ai` `@yukioshi/ai/effect` | [errors/incomplete](errors/incomplete.ts), [errors/reasons](errors/reasons.ts), [errors/retry](errors/retry.ts) and 3 more | [providers/custom-api](providers/custom-api.effect.ts), [testing/test-llm](testing/test-llm.effect.ts) | both |
| `Api` | `@yukioshi/ai` `@yukioshi/ai/effect` | [providers/custom-api](providers/custom-api.ts) | [providers/custom-api](providers/custom-api.effect.ts) | both |
| `CompactionPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `EffortPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `Media` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/inputs](media/inputs.ts) | [media/inputs](media/inputs.effect.ts), [testing/test-ai](testing/test-ai.effect.ts) | both |
| `MediaPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | — | — | not covered |
| `Message` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/conversation](basics/conversation.ts), [basics/generate](basics/generate.ts), [basics/messages](basics/messages.ts) and 8 more | [basics/conversation](basics/conversation.effect.ts), [basics/generate](basics/generate.effect.ts), [basics/messages](basics/messages.effect.ts) and 9 more | both |
| `ModelID` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `Provider` | `@yukioshi/ai` `@yukioshi/ai/effect` | [providers/catalog](providers/catalog.ts), [providers/custom-api](providers/custom-api.ts), [providers/provider-make](providers/provider-make.ts) | [providers/catalog](providers/catalog.effect.ts), [providers/custom-api](providers/custom-api.effect.ts), [providers/provider-make](providers/provider-make.effect.ts) | both |
| `ProviderID` | `@yukioshi/ai` `@yukioshi/ai/effect` | — | [basics/messages](basics/messages.effect.ts) | Effect only |
| `ReasoningEfforts` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `ReasoningPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `Secret` | `@yukioshi/ai` `@yukioshi/ai/effect` | [providers/built-in](providers/built-in.ts) | [providers/built-in](providers/built-in.effect.ts) | both |
| `StreamEvent` | `@yukioshi/ai` `@yukioshi/ai/effect` | [providers/custom-api](providers/custom-api.ts) | [providers/custom-api](providers/custom-api.effect.ts), [testing/test-llm](testing/test-llm.effect.ts) | both |
| `SystemPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `TextPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `ToolCallPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `ToolDefinition` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `ToolEntry` | `@yukioshi/ai` `@yukioshi/ai/effect` | — | — | not covered |
| `ToolNamespace` | `@yukioshi/ai` `@yukioshi/ai/effect` | — | — | not covered |
| `ToolResultPart` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts) | [basics/messages](basics/messages.effect.ts) | both |
| `ToolResultValue` | `@yukioshi/ai` `@yukioshi/ai/effect` | — | — | not covered |
| `WebSocket` | `@yukioshi/ai` `@yukioshi/ai/effect` | [websocket/pool](websocket/pool.ts) | [websocket/pool](websocket/pool.effect.ts) | both |
| `ai` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/messages](basics/messages.ts), [basics/stream](basics/stream.ts), [basics/text](basics/text.ts) and 7 more | [basics/conversation](basics/conversation.effect.ts), [basics/generate](basics/generate.effect.ts), [basics/messages](basics/messages.effect.ts) and 38 more | both |
| `isContextOverflow` | `@yukioshi/ai` `@yukioshi/ai/effect` | [errors/reasons](errors/reasons.ts) | [errors/reasons](errors/reasons.effect.ts) | both |
| `isRetryable` | `@yukioshi/ai` `@yukioshi/ai/effect` | [errors/reasons](errors/reasons.ts) | [errors/reasons](errors/reasons.effect.ts) | both |
| `tool` | `@yukioshi/ai` `@yukioshi/ai/effect` | [tools/async-tools](tools/async-tools.ts), [tools/bash-agent](tools/bash-agent.ts), [tools/freeform](tools/freeform.ts) and 3 more | [testing/test-llm](testing/test-llm.effect.ts), [tools/async-tools](tools/async-tools.effect.ts), [tools/bash-agent](tools/bash-agent.effect.ts) and 4 more | both |
| `ai.bytes` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/google-interactions-image](media/google-interactions-image.ts), [media/image](media/image.ts), [media/inputs](media/inputs.ts) and 1 more | [media/google-interactions-image](media/google-interactions-image.effect.ts), [media/image](media/image.effect.ts), [media/inputs](media/inputs.effect.ts) and 1 more | both |
| `ai.base64` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/inputs](media/inputs.ts) | [media/inputs](media/inputs.effect.ts) | both |
| `ai.dataUrl` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/inputs](media/inputs.ts) | [media/inputs](media/inputs.effect.ts) | both |
| `ai.chunks` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/inputs](media/inputs.ts) | [media/inputs](media/inputs.effect.ts) | both |
| `ai.materialize` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/inputs](media/inputs.ts), [media/video](media/video.ts) | [media/inputs](media/inputs.effect.ts), [media/video](media/video.effect.ts) | both |
| `ai.file` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/decisions](media/decisions.ts), [media/inputs](media/inputs.ts), [media/transcription-jobs](media/transcription-jobs.ts) and 1 more | [media/decisions](media/decisions.effect.ts), [media/inputs](media/inputs.effect.ts), [media/transcription-jobs](media/transcription-jobs.effect.ts) and 1 more | both |
| `ai.write` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/image](media/image.ts), [media/inputs](media/inputs.ts), [media/speech](media/speech.ts) and 1 more | [media/inputs](media/inputs.effect.ts) | both |
| `ai.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/conversation](basics/conversation.ts), [basics/messages](basics/messages.ts), [basics/stream](basics/stream.ts) and 3 more | [basics/conversation](basics/conversation.effect.ts), [basics/messages](basics/messages.effect.ts), [basics/stream](basics/stream.effect.ts) and 4 more | both |
| `ai.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/conversation](basics/conversation.ts), [basics/generate](basics/generate.ts), [basics/outcomes](basics/outcomes.ts) and 6 more | [basics/conversation](basics/conversation.effect.ts), [basics/generate](basics/generate.effect.ts), [basics/outcomes](basics/outcomes.effect.ts) and 7 more | both |
| `ai.text` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/text](basics/text.ts), [errors/incomplete](errors/incomplete.ts), [errors/reasons](errors/reasons.ts) and 9 more | [basics/text](basics/text.effect.ts), [errors/incomplete](errors/incomplete.effect.ts), [errors/reasons](errors/reasons.effect.ts) and 9 more | both |
| `ai.stream` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/raw-events](basics/raw-events.ts), [basics/stream](basics/stream.ts) | [basics/raw-events](basics/raw-events.effect.ts), [basics/stream](basics/stream.effect.ts) | both |
| `ai.loop` | `@yukioshi/ai` `@yukioshi/ai/effect` | [tools/bash-agent](tools/bash-agent.ts), [tools/loop](tools/loop.ts), [tools/schemas](tools/schemas.ts) | [testing/test-llm](testing/test-llm.effect.ts), [tools/bash-agent](tools/bash-agent.effect.ts), [tools/loop](tools/loop.effect.ts) and 1 more | both |
| `ai.collect` | `@yukioshi/ai` `@yukioshi/ai/effect` | [basics/stream](basics/stream.ts), [tools/loop](tools/loop.ts), [tools/schemas](tools/schemas.ts) | [basics/stream](basics/stream.effect.ts), [testing/test-llm](testing/test-llm.effect.ts), [tools/bash-agent](tools/bash-agent.effect.ts) and 2 more | both |
| `ai.compact` | `@yukioshi/ai` `@yukioshi/ai/effect` | [compaction/checkpoint](compaction/checkpoint.ts), [compaction/endpoint](compaction/endpoint.ts) | [compaction/checkpoint](compaction/checkpoint.effect.ts), [compaction/endpoint](compaction/endpoint.effect.ts) | both |
| `ai.canCompact` | `@yukioshi/ai` `@yukioshi/ai/effect` | [compaction/endpoint](compaction/endpoint.ts) | [compaction/checkpoint](compaction/checkpoint.effect.ts) | both |
| `ai.image.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/requests](media/requests.ts) | [media/requests](media/requests.effect.ts) | both |
| `ai.image.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/google-interactions-image](media/google-interactions-image.ts), [media/image](media/image.ts) | [media/google-interactions-image](media/google-interactions-image.effect.ts), [media/image](media/image.effect.ts), [testing/test-ai](testing/test-ai.effect.ts) | both |
| `ai.image.stream` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/image-stream](media/image-stream.ts) | [media/image-stream](media/image-stream.effect.ts) | both |
| `ai.image.start` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/image-jobs](media/image-jobs.ts) | [media/image-jobs](media/image-jobs.effect.ts) | both |
| `ai.image.status` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/image-jobs](media/image-jobs.ts) | [media/image-jobs](media/image-jobs.effect.ts) | both |
| `ai.image.result` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/image-jobs](media/image-jobs.ts) | [media/image-jobs](media/image-jobs.effect.ts) | both |
| `ai.image.cancel` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/image-jobs](media/image-jobs.ts) | [media/image-jobs](media/image-jobs.effect.ts) | both |
| `ai.decision.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/requests](media/requests.ts) | [media/requests](media/requests.effect.ts) | both |
| `ai.decision.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/decisions](media/decisions.ts) | [media/decisions](media/decisions.effect.ts) | both |
| `ai.embedding.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/requests](media/requests.ts) | [media/requests](media/requests.effect.ts) | both |
| `ai.embedding.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/embeddings](media/embeddings.ts) | [media/embeddings](media/embeddings.effect.ts) | both |
| `ai.video.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/requests](media/requests.ts) | [media/requests](media/requests.effect.ts) | both |
| `ai.video.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/video](media/video.ts) | [media/video](media/video.effect.ts) | both |
| `ai.video.stream` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/video-stream](media/video-stream.ts) | [media/video-stream](media/video-stream.effect.ts) | both |
| `ai.video.start` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/video-jobs](media/video-jobs.ts) | [media/video-jobs](media/video-jobs.effect.ts) | both |
| `ai.video.status` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/video-jobs](media/video-jobs.ts) | [media/video-jobs](media/video-jobs.effect.ts) | both |
| `ai.video.result` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/video-jobs](media/video-jobs.ts) | [media/video-jobs](media/video-jobs.effect.ts) | both |
| `ai.video.cancel` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/video-jobs](media/video-jobs.ts) | [media/video-jobs](media/video-jobs.effect.ts) | both |
| `ai.speech.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/requests](media/requests.ts) | [media/requests](media/requests.effect.ts) | both |
| `ai.speech.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/speech](media/speech.ts) | [media/speech](media/speech.effect.ts) | both |
| `ai.speech.stream` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/speech](media/speech.ts) | [media/speech](media/speech.effect.ts) | both |
| `ai.transcription.request` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/requests](media/requests.ts) | [media/requests](media/requests.effect.ts) | both |
| `ai.transcription.generate` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/transcription](media/transcription.ts) | [media/transcription](media/transcription.effect.ts) | both |
| `ai.transcription.stream` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/transcription](media/transcription.ts) | [media/transcription](media/transcription.effect.ts) | both |
| `ai.transcription.start` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/transcription-jobs](media/transcription-jobs.ts) | [media/transcription-jobs](media/transcription-jobs.effect.ts) | both |
| `ai.transcription.status` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/transcription-jobs](media/transcription-jobs.ts) | [media/transcription-jobs](media/transcription-jobs.effect.ts) | both |
| `ai.transcription.result` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/transcription-jobs](media/transcription-jobs.ts) | [media/transcription-jobs](media/transcription-jobs.effect.ts) | both |
| `ai.transcription.cancel` | `@yukioshi/ai` `@yukioshi/ai/effect` | [media/transcription-jobs](media/transcription-jobs.ts) | [media/transcription-jobs](media/transcription-jobs.effect.ts) | both |
| `AIErrorReason` | `@yukioshi/ai/effect` | — | — | not covered |
| `AssistantMessage` | `@yukioshi/ai/effect` | — | — | not covered |
| `CacheHint` | `@yukioshi/ai/effect` | — | — | not covered |
| `CachePolicy` | `@yukioshi/ai/effect` | — | — | not covered |
| `CachePolicyObject` | `@yukioshi/ai/effect` | — | — | not covered |
| `CacheTTL` | `@yukioshi/ai/effect` | — | — | not covered |
| `ChoiceAnswer` | `@yukioshi/ai/effect` | — | — | not covered |
| `ChoiceQuestion` | `@yukioshi/ai/effect` | — | — | not covered |
| `ChoiceValue` | `@yukioshi/ai/effect` | — | — | not covered |
| `CompactionCheckpointResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `CompactionResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `ContentBlockID` | `@yukioshi/ai/effect` | — | — | not covered |
| `ContentPart` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionAnswer` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionErrorAnswer` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionErrorReason` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionJsonPart` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionMediaPart` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionPart` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionQuestion` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `DecisionTextPart` | `@yukioshi/ai/effect` | — | — | not covered |
| `EmbeddingModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `EmbeddingResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `EmbeddingValue` | `@yukioshi/ai/effect` | — | — | not covered |
| `Finish` | `@yukioshi/ai/effect` | — | — | not covered |
| `FinishDetails` | `@yukioshi/ai/effect` | — | — | not covered |
| `FinishReason` | `@yukioshi/ai/effect` | — | — | not covered |
| `Freeform` | `@yukioshi/ai/effect` | — | — | not covered |
| `GenerationOptions` | `@yukioshi/ai/effect` | — | — | not covered |
| `HttpContext` | `@yukioshi/ai/effect` | — | — | not covered |
| `HttpRateLimitDetails` | `@yukioshi/ai/effect` | — | — | not covered |
| `HttpTimeout` | `@yukioshi/ai/effect` | — | — | not covered |
| `ImageAspectRatio` | `@yukioshi/ai/effect` | — | — | not covered |
| `ImageEvent` | `@yukioshi/ai/effect` | — | — | not covered |
| `ImageModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `ImageResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `JsonSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `LanguageModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `MediaEvent` | `@yukioshi/ai/effect` | — | — | not covered |
| `MessageRole` | `@yukioshi/ai/effect` | — | — | not covered |
| `NativeMetadata` | `@yukioshi/ai/effect` | — | — | not covered |
| `NativeOptions` | `@yukioshi/ai/effect` | — | — | not covered |
| `PartialResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `PredicateAnswer` | `@yukioshi/ai/effect` | — | — | not covered |
| `PredicateQuestion` | `@yukioshi/ai/effect` | — | — | not covered |
| `RawEvent` | `@yukioshi/ai/effect` | — | — | not covered |
| `ReasoningDelta` | `@yukioshi/ai/effect` | — | — | not covered |
| `ReasoningEffort` | `@yukioshi/ai/effect` | — | — | not covered |
| `ReasoningEnd` | `@yukioshi/ai/effect` | — | — | not covered |
| `ReasoningStart` | `@yukioshi/ai/effect` | — | — | not covered |
| `RequestEncoding` | `@yukioshi/ai/effect` | — | — | not covered |
| `ResponseID` | `@yukioshi/ai/effect` | — | — | not covered |
| `ScoreAnswer` | `@yukioshi/ai/effect` | — | — | not covered |
| `ScoreQuestion` | `@yukioshi/ai/effect` | — | — | not covered |
| `SpeechEvent` | `@yukioshi/ai/effect` | — | — | not covered |
| `SpeechModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `SpeechResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `SpeechTimestamp` | `@yukioshi/ai/effect` | — | — | not covered |
| `SpeechVoice` | `@yukioshi/ai/effect` | — | — | not covered |
| `StepFinish` | `@yukioshi/ai/effect` | — | — | not covered |
| `StepStart` | `@yukioshi/ai/effect` | — | — | not covered |
| `SystemMessage` | `@yukioshi/ai/effect` | — | — | not covered |
| `TextDelta` | `@yukioshi/ai/effect` | — | — | not covered |
| `TextEnd` | `@yukioshi/ai/effect` | — | — | not covered |
| `TextStart` | `@yukioshi/ai/effect` | — | — | not covered |
| `TimeoutScope` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolCall` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolCallID` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolChanges` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolChoice` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolFailure` | `@yukioshi/ai/effect` | — | [tools/bash-agent](tools/bash-agent.effect.ts) | Effect only |
| `ToolInputDelta` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolInputEnd` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolInputError` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolInputStart` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolMessage` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolResult` | `@yukioshi/ai/effect` | — | — | not covered |
| `ToolRuntime` | `@yukioshi/ai/effect` | — | — | not covered |
| `TranscriptionEvent` | `@yukioshi/ai/effect` | — | — | not covered |
| `TranscriptionModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `TranscriptionResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `TranscriptionSegment` | `@yukioshi/ai/effect` | — | — | not covered |
| `TranscriptionTimestamps` | `@yukioshi/ai/effect` | — | — | not covered |
| `TranscriptionWord` | `@yukioshi/ai/effect` | — | — | not covered |
| `TransportOperation` | `@yukioshi/ai/effect` | — | — | not covered |
| `TransportType` | `@yukioshi/ai/effect` | — | — | not covered |
| `Usage` | `@yukioshi/ai/effect` | — | — | not covered |
| `UserMessage` | `@yukioshi/ai/effect` | — | — | not covered |
| `VideoAspectRatio` | `@yukioshi/ai/effect` | — | — | not covered |
| `VideoEvent` | `@yukioshi/ai/effect` | — | — | not covered |
| `VideoModelSchema` | `@yukioshi/ai/effect` | — | — | not covered |
| `VideoResponse` | `@yukioshi/ai/effect` | — | — | not covered |
| `Test` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `TestAI` | `@yukioshi/ai/testing` | — | [testing/test-ai](testing/test-ai.effect.ts) | Effect only |
| `TestLLM` | `@yukioshi/ai/testing` | — | [testing/test-ai](testing/test-ai.effect.ts), [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `compileRequest` | `@yukioshi/ai/testing` | — | [testing/test-ai](testing/test-ai.effect.ts) | Effect only |
| `complete` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `failAfter` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `hangAfter` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `layer` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `stop` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `text` | `@yukioshi/ai/testing` | — | [testing/test-ai](testing/test-ai.effect.ts), [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `textWithUsage` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `toolCall` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `toolCalls` | `@yukioshi/ai/testing` | — | [testing/test-llm](testing/test-llm.effect.ts) | Effect only |
| `ChatCompletions` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts), [providers/provider-make](providers/provider-make.ts) | [providers/catalog](providers/catalog.effect.ts), [providers/provider-make](providers/provider-make.effect.ts) | both |
| `CohereChat` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `Converse` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `Gemini` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `Interactions` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `Messages` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `MistralChat` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `OpenAIEmbeddings` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `OpenAIImages` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `Responses` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `SystemOne` | `@yukioshi/ai/apis` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `Extraction` | `@yukioshi/ai/experimental` | — | — | not covered |
| `ExtractionResponse` | `@yukioshi/ai/experimental` | — | — | not covered |
| `Realtime` | `@yukioshi/ai/experimental` | — | — | not covered |
| `cloudflareWorkersAIExtractionModel` | `@yukioshi/ai/experimental` | — | — | not covered |
| `alibaba` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `amazonBedrock` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `anthropic` | `@yukioshi/ai/providers` | [providers/built-in](providers/built-in.ts), [tools/bash-agent](tools/bash-agent.ts) | [providers/built-in](providers/built-in.effect.ts), [tools/bash-agent](tools/bash-agent.effect.ts) | both |
| `anthropicCompatible` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `assemblyai` | `@yukioshi/ai/providers` | [media/requests](media/requests.ts), [media/transcription-jobs](media/transcription-jobs.ts) | [media/requests](media/requests.effect.ts), [media/transcription-jobs](media/transcription-jobs.effect.ts) | both |
| `azure` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `baseten` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `byteplus` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `cartesia` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `cerebras` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `cloudflareAIGateway` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `cloudflareWorkersAI` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `cohere` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `deepgram` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `deepinfra` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `deepseek` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `digitalocean` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `elevenlabs` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `fireworks` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `google` | `@yukioshi/ai/providers` | [media/google-interactions-image](media/google-interactions-image.ts), [providers/built-in](providers/built-in.ts) | [media/google-interactions-image](media/google-interactions-image.effect.ts), [providers/built-in](providers/built-in.effect.ts) | both |
| `googleVertex` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `groq` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `meta` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `minimax` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `mistral` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `moonshot` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `openai` | `@yukioshi/ai/providers` | [basics/conversation](basics/conversation.ts), [basics/generate](basics/generate.ts), [basics/messages](basics/messages.ts) and 29 more | [basics/conversation](basics/conversation.effect.ts), [basics/generate](basics/generate.effect.ts), [basics/messages](basics/messages.effect.ts) and 30 more | both |
| `openaiCompatible` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `yukioshi` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `openrouter` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `togetherai` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `typesafeAI` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `venice` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `vercelAIGateway` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `volcengine` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `xai` | `@yukioshi/ai/providers` | [media/requests](media/requests.ts), [media/video-jobs](media/video-jobs.ts), [media/video-stream](media/video-stream.ts) and 1 more | [media/requests](media/requests.effect.ts), [media/video-jobs](media/video-jobs.effect.ts), [media/video-stream](media/video-stream.effect.ts) and 1 more | both |
| `zai` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
| `zaiCodingPlan` | `@yukioshi/ai/providers` | [providers/catalog](providers/catalog.ts) | [providers/catalog](providers/catalog.effect.ts) | both |
<!-- /audit -->
<!-- prettier-ignore-end -->
