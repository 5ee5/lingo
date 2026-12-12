"""Extract Alegreya ExtraBold Italic outlines as SVG path data (font units, y up)."""
import json
import sys

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

src, weight, text = sys.argv[1], float(sys.argv[2]), sys.argv[3]
font = instancer.instantiateVariableFont(TTFont(src), {"wght": weight})
gs = font.getGlyphSet()
cmap = font.getBestCmap()
upm = font["head"].unitsPerEm

pen = SVGPathPen(gs)
bounds = BoundsPen(gs)
x = 0
for ch in text:
    name = cmap[ord(ch)]
    g = gs[name]
    g.draw(TransformPen(pen, (1, 0, 0, 1, x, 0)))
    g.draw(TransformPen(bounds, (1, 0, 0, 1, x, 0)))
    x += g.width

print(json.dumps({"d": pen.getCommands(), "bounds": bounds.bounds, "advance": x, "upm": upm}))
