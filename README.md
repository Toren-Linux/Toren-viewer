# Toren Viewer

Opens almost any file, read-only, in one window. Made for [Toren Linux](https://github.com/Toren-Linux/Toren-Linux); works on any Linux desktop.

    toren-viewer FILE

## What it opens

| Kind | Formats |
|---|---|
| Pictures | PNG, JPEG, WebP, GIF and other animations, BMP, TIFF, ICO, TGA, QOI, SVG, JPEG XL, Krita, OpenRaster |
| Pictures, with ImageMagick | PSD, HEIC, AVIF, JPEG 2000, XCF, camera RAW |
| Pages | PDF, CBZ comics |
| Documents | Word, PowerPoint, OpenDocument, RTF, EPUB, HTML, Markdown, Jupyter notebooks |
| Tables | Excel, OpenDocument, CSV, TSV, SQLite |
| Code and text | Coloured by language, in any common encoding |
| Archives | ZIP, 7z, tar and its compressed kinds; RAR, ISO, DEB, RPM and CAB with bsdtar |
| Video and sound | Plays in the window with mpv's engine (`libmpv.so.2`); pictures, details and moving bars with ffmpeg |
| 3D models | STL, OBJ, PLY, OFF |
| Fonts | A sample of the letters |
| Everything else | Its bytes |

Documents are shown as readable text with their headings, tables and pictures, not with their exact page layout.

## Keys

| Key | Does |
|---|---|
| ← → | Previous or next file in the folder |
| ↑ ↓ Page Up Page Down Home End | Scroll |
| + − 0 1 | Larger, smaller, fit, actual size |
| Ctrl+F | Find |
| R S P | Rotate, slideshow, play or pause |
| Ctrl+Page Up, Ctrl+Page Down | Previous or next sheet |
| U | Source of Markdown and HTML |
| I B | Details, files in the folder |
| F | Full screen |
| Ctrl+K, Ctrl+Shift+C | Copy the content, copy the path |
| Enter | Open in the default app |
| Space, Esc | Close |
| Ctrl+← Ctrl+→ | Previous or next file, also while something plays |

Video and sound: Space plays and pauses, ← → jump 5 seconds, ↑ ↓ change the volume, M mutes.
`toren-viewer --play FILE` starts at once.

## Build

    cargo build --release

`tests/samples.py DIR` makes a small file of each kind to try. MIT licence.
