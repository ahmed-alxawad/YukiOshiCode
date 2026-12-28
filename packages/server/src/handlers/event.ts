import { BackgroundAgentsEvent } from "@yukioshi/schema/background-agents-event"
import * as BackgroundAgentsListeners from "@yukioshi/core/background-agents/listeners"
import { Event } from "@yukioshi/schema/event"
import { Effect, Stream } from "effect"
import { HttpServerResponse } from "effect/http"
import { HttpApiBuilder } from "effect/http-api"
import { Api } from "../api"
import { EventFeed } from "../event-feed"

export const EventHandler = HttpApiBuilder.group(Api, "server.event", (handlers) =>
  Effect.gen(function* () {
    const feed = yield* EventFeed.Service
    return handlers.handleRaw("event.subscribe", (ctx) =>
      Effect.gen(function* () {
        // A stream that asks for the background agents' job events holds a listener of them until it closes: the
        // jobs are followed only while someone listens.
        const listensToJobs = ctx.query.types?.includes(BackgroundAgentsEvent.Job.type) === true
        const output = Stream.unwrap(
          Effect.gen(function* () {
            if (listensToJobs) yield* BackgroundAgentsListeners.listen
            return yield* feed
              .subscribe(ctx.query.types)
              .pipe(
                Effect.map((subscription) =>
                  Stream.make(
                    EventFeed.frame({
                      id: Event.ID.create(),
                      type: "server.connected",
                      data: { stream: subscription.id },
                    }),
                  ).pipe(Stream.concat(subscription.events)),
                ),
              )
          }),
        )
        const heartbeat = Stream.tick("15 seconds").pipe(Stream.map(() => ": heartbeat\n\n"))
        return HttpServerResponse.stream(
          output.pipe(Stream.merge(heartbeat, { haltStrategy: "left" }), Stream.encodeText),
          {
            contentType: "text/event-stream",
            headers: {
              "Cache-Control": "no-cache, no-transform",
              "X-Accel-Buffering": "no",
              "X-Content-Type-Options": "nosniff",
            },
          },
        )
      }),
    )
  }),
)
