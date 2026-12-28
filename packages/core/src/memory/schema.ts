// Adapted from YukiOshi Code, commit d8dbcdc2c6ed299074d1d71f8e70f91d53fe1ceb (MIT License), for OpenCode 2.6.7.
// Kept the explicit three-file taxonomy; storage remains outside SQLite.
export namespace MemorySchema {
  export const Sources = ["project.md", "environment.md", "corrections.md"] as const
  export type Source = (typeof Sources)[number]
}
