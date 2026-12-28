import { Lsp } from "@yukioshi/schema/lsp"
import { Location } from "@yukioshi/schema/location"
import { Schema } from "effect"
import { HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api"
import { LocationQuery, locationQueryOpenApi } from "./location.js"

export const LspGroup = HttpApiGroup.make("server.lsp").add(
  HttpApiEndpoint.get("lsp.status", "/api/lsp", {
    query: LocationQuery,
    success: Location.response(Schema.Array(Lsp.Status)),
  })
    .annotateMerge(locationQueryOpenApi)
    .annotateMerge(
      OpenApi.annotations({
        identifier: "lsp.status",
        summary: "Language server status",
        description: "List the language servers this project started, and those that are unavailable with the reason.",
      }),
    ),
)
