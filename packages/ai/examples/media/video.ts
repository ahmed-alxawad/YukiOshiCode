// #region docs
import { ai } from "@yukioshi/ai"
import { xai } from "@yukioshi/ai/providers"
// #endregion
import { AI } from "@yukioshi/ai"

export async function main(fetch?: typeof globalThis.fetch) {
  const client = fetch ? AI.make({ fetch }) : ai
  {
    const ai = client
    // #region video
    const model = xai().video("grok-imagine-video-1.5")

    // Submits the job, polls it every 5 seconds (in milliseconds here) and returns the videos.
    const { videos } = await ai.video.generate(
      {
        model,
        prompt: "A single red balloon drifting slowly upward against a clear blue sky.",
        aspect: "16:9",
        resolution: "480p",
        duration: 2,
      },
      { poll: { interval: 5_000, timeout: 10 * 60_000 } },
    )
    // Finished videos are usually URLs that expire: download them with ai.write, ai.chunks or ai.materialize.
    const video = await ai.materialize(videos[0])
    // #endregion
    return { mediaType: video.mediaType, source: video.source.type }
  }
}

export async function docsExample() {
  // #region docs
  const { videos } = await ai.video.generate(
    {
      model: xai().video("grok-imagine-video-1.5"),
      prompt: "A red balloon drifting up against a blue sky.",
      aspect: "16:9",
      duration: 2,
    },
    { poll: { interval: 5_000, timeout: 10 * 60_000 } },
  )
  await ai.write(videos[0], "balloon.mp4")
  // #endregion
}

if (import.meta.main) console.log(await main())