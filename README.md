# Toren Viewer

Opens almost any file in one window. It never writes to the file it shows: changed pictures are saved as copies. Made for [Toren Linux](https://github.com/Toren-Linux/Toren-Linux); works on any Linux desktop.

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

## What it can do with them

- **PDF**: find, select and copy words; previews of the pages and the table of contents at the side; asks for the password of a locked file.
- **Mark a PDF**: highlight words, draw, write a note, or sign with a drawn signature, and save it as a copy. The marks are ordinary PDF notes. The signature is a drawing, not a digital certificate.
- **Links** in a PDF open in the browser, or go to their page.
- **Read words in pictures and scans** with Tesseract (`tesseract-ocr`), to select, copy and find them. It runs on this computer.
- **Folders** as a list or as small pictures.
- **Archives**: open a file inside without unpacking the rest, or extract everything to a new folder (with bsdtar).
- **Pictures**: crop and turn into a copy, set as wallpaper (on Toren), and the camera, lens, time and place of a photo in the details.
- **Any file**: rename, or move to the trash (with gio).
- **Print** PDFs and pictures (with CUPS).
- Long documents and videos open where they were left. The places are kept in `~/.local/state/toren-viewer/places.json`.

## Keys

| Key | Does |
|---|---|
| ← → | Previous or next file in the folder |
| ↑ ↓ Page Up Page Down Home End | Scroll |
| + − 0 1 | Larger, smaller, fit, actual size |
| Ctrl+F or / | Find |
| R S P | Rotate, slideshow, play or pause |
| Ctrl+Page Up, Ctrl+Page Down | Previous or next sheet |
| U | Source of Markdown, HTML and Jupyter notebooks |
| I B | Details; files, pages and contents at the side |
| F or F11 | Full screen |
| Ctrl+K, Ctrl+Shift+C | Copy the content, copy the path |
| Ctrl+C | Copy the selected words of a PDF |
| M | Mark and sign a PDF; Ctrl+Z undoes, Ctrl+S saves the copy |
| T | Read the words in a picture or a scan |
| G | The folder as small pictures |
| C | Crop a picture; Enter or Ctrl+S saves the copy |
| Ctrl+S | Save a turned picture as a copy |
| Ctrl+E | Extract an archive |
| Ctrl+P | Print |
| F2, Delete | Rename, move to the trash |
| Backspace | From a file in an archive back to the archive, or from a file back to the grid |
| Enter | Open in another app |
| Space, Esc, Q, Ctrl+W, Ctrl+Q | Close |
| Ctrl+← Ctrl+→ | Previous or next file, also while something plays |

Video and sound: Space or P plays and pauses, ← → jump 5 seconds, ↑ ↓ change the volume, M mutes.
`toren-viewer --play FILE` starts at once.

## Build

    cargo build --release

`tests/samples.py DIR` makes a small file of each kind to try. MIT licence.
