import { Effect } from "effect"
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http"
import { isAllowedHost, isLoopbackBind, type CorsOptions } from "../cors"

type HostGuardOptions = CorsOptions & { readonly hostname?: string; readonly password?: string }

// A DNS-rebinding page can reach a passwordless loopback listener with its own Host value. Password protected
// listeners already reject requests without credentials and may sit behind a proxy that rewrites Host.
export const hostGuardLayer = (options?: HostGuardOptions) =>
  HttpRouter.middleware(
    (app) =>
      Effect.gen(function* () {
        if (!isLoopbackBind(options?.hostname) || options?.password) return yield* app
        const request = yield* HttpServerRequest.HttpServerRequest
        if (isAllowedHost(request.headers.host, options)) return yield* app
        return HttpServerResponse.jsonUnsafe({ error: "Forbidden: unexpected Host header" }, { status: 403 })
      }),
    { global: true },
  )
