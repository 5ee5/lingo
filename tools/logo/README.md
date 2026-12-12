# Logo

The mark is the "next lesson" square from the home page (a grid square drawn in ink with a solid
ink shadow) holding an Alegreya ExtraBold Italic "l". Letters are real Alegreya outlines, so the
files don't depend on web fonts.

Colours: ink `#1d3a8a` on paper `#fafbfd`; in dark mode, chalk `#efd98a` on `#17221f`.

To rebuild (needs `fonttools`, `rsvg-convert` and Pillow):

```bash
curl -fsSLo Alegreya-Italic.ttf 'https://github.com/google/fonts/raw/main/ofl/alegreya/Alegreya-Italic%5Bwght%5D.ttf'
python3 glyphs.py Alegreya-Italic.ttf 800 l > glyph-l.json
python3 glyphs.py Alegreya-Italic.ttf 800 lingo > glyph-lingo.json
python3 make.py build
```

`make.py` writes `favicon.svg` (follows light/dark), `logo.svg` (mark + wordmark), `mark.svg`,
`mark-tile.svg` (on paper, for app icons) and `mark-16.svg` (pixel-aligned, for `favicon.ico`).
The PNGs in `app/icons/` and `app/favicon.ico` are rendered from those with `rsvg-convert`. The
inline copy in `app/src/icons.rs` (`Logo`) uses the same letter outline and transform.
