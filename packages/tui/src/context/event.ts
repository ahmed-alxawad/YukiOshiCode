import type { YukiOshiEvent } from "@yukioshi/client"
import { useClient } from "./client"

type EventMetadata = {
  directory: string | undefined
}
type YukiOshiEventMap = { [Type in YukiOshiEvent["type"]]: Extract<YukiOshiEvent, { type: Type }> }

export function useEvent() {
  const client = useClient()

  function subscribe(handler: (event: YukiOshiEvent, metadata: EventMetadata) => void) {
    return client.event.listen(({ details }) => {
      if (details.type === "server.connected") return
      handler(details, { directory: details.location?.directory })
    })
  }

  function on<T extends YukiOshiEvent["type"]>(
    type: T,
    handler: (event: YukiOshiEventMap[T], metadata: EventMetadata) => void,
  ) {
    return client.event.on(type, (event) => {
      handler(event, { directory: event.location?.directory })
    })
  }

  return {
    subscribe,
    on,
  }
}
