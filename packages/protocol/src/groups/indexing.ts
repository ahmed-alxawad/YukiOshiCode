import { Indexing } from "@yukioshi/schema/indexing"
import { Location } from "@yukioshi/schema/location"
import { HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api"
import { LocationQuery, locationQueryOpenApi } from "./location.js"

export const IndexingGroup = HttpApiGroup.make("server.indexing").add(
  HttpApiEndpoint.get("indexing.status", "/api/indexing", {
    query: LocationQuery,
    success: Location.response(Indexing.Status),
  })
    .annotateMerge(locationQueryOpenApi)
    .annotateMerge(
      OpenApi.annotations({
        identifier: "indexing.status",
        summary: "Codebase index status",
        description:
          "Show whether the semantic code index is on, and how far it has got. Reads the state only: it never starts indexing.",
      }),
    ),
)
