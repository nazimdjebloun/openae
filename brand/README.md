# openAE brand

**Name:** openAE, the Open Agentic Environment. Lower-case "open", capital
"AE", also at the start of a sentence.

**Line:** An open source, private and secure home for your coding agents.

The mark is "AE" folded into one shape: the A's bright front slab, and the E
behind it, falling into its shadow. The wordmark sets a light "open" against
a heavy "AE"; there the fold becomes a cut, so it works in one color.

| File | Use |
| ---- | --- |
| `icon.svg` | The app icon, 40 px and up |
| `icon-small.svg` | The same icon redrawn for 32 px and under: heavier, no rim |
| `icon-128.png` … `icon-1024.png` | The app icon where SVG isn't taken |
| `openae.ico`, `openae.rc` | The Windows program's icon and name; `build.rs` puts them into `openae.exe` |
| `mark-dark.svg`, `mark-light.svg` | The flat mark, no tile |
| `wordmark-dark.svg`, `wordmark-light.svg` | The name |
| `social-preview.png` | GitHub's link preview (Settings → General → Social preview) |

`*-dark` is for dark backgrounds and `*-light` for light ones.

This folder is outside `assets/` on purpose: everything in `assets/` is
bundled into the program. The app has its own copies of the icon and the
one-color wordmark: `assets/brands/openae-icon.svg` and
`openae-wordmark.svg`.

## Colors

| | Hex |
| - | --- |
| Tile, top to bottom | `#2b2a31` → `#1a1a1f` → `#09090c` |
| Ivory, top to bottom | `#f1efe9` → `#c6c4bd` |
| Back slab, fold to foot | `#3b3a40` → `#6d6c70` → `#a3a19d` |
| Wordmark, on dark | `#b5b3b0` and `#efede7` |
| Wordmark, on light | `#5d5c63` and `#17171b` |
