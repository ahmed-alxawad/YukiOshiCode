# YukiOshi Code brand assets

These are the original YukiOshi Code product logos supplied by the project owner. They are distinct from the parent-brand YukiOshi logos and should not be relabeled as those assets.

- `yukioshi-code-wordmark-light.png` — wide geometric snowflake wordmark for light backgrounds and repository/product headers.
- `yukioshi-code-emblem-dark.png` — square snowflake-and-code emblem composed for dark backgrounds.

Keep the original files intact. Any cropped, transparent, monochrome, favicon-sized, or otherwise derived variant should be added as a separately named asset rather than replacing these originals.

- `yukioshi-code-emblem-light.png` — the same emblem and wordmark for light backgrounds.

The terminal UI shows traced versions of both emblem files (the emblem and the "YukiOshi" wordmark drawn with quadrant block characters): the dark one in dark mode, the light one in light mode. After changing either file, regenerate them with `python3 packages/tui/script/generate-logo.py` (requires Pillow).

The headers in `assets/readme/` show the unchanged wordmark (light mode) and the unchanged dark emblem on a wider background of its own colour (dark mode), made smaller for the repository's README.
