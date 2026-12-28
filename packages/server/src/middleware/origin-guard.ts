import { Effect } from "effect"
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http"
import { isAllowedRequestOrigin, type CorsOptions } from "../cors"

const safeMethods = new Set(["GET", "HEAD", "OPTIONS"])

// CORS controls which browser pages can read a response. It does not stop a simple cross-origin POST from being sent.
export const originGuardLayer = (options?: CorsOptions) =>
  HttpRouter.middleware(
    (app) =>
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest
        if (safeMethods.has(request.method) || isAllowedRequestOrigin(request.headers.origin, request.headers.host, options))
          return yield* app
        return HttpServerResponse.jsonUnsafe({ error: "Forbidden: origin not allowed" }, { status: 403 })
      }),
    { global: true },
  )
