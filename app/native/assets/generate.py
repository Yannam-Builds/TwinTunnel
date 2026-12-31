"""Build native font instances from the WebView's installed Fontsource files."""

from pathlib import Path
from subprocess import PIPE, run
from types import SimpleNamespace
import sys


def decompress(data):
    script = (
        "const fs = require('node:fs'); "
        "const zlib = require('node:zlib'); "
        "process.stdout.write(zlib.brotliDecompressSync(fs.readFileSync(0)));"
    )
    return run(["node", "-e", script], input=data, stdout=PIPE, check=True).stdout


# fontTools uses Brotli only to read these WOFF2 sources. Node supplies it.
sys.modules["brotli"] = SimpleNamespace(decompress=decompress)

from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables._k_e_r_n import KernTable_format_0
from fontTools.varLib.instancer import instantiateVariableFont


ASSETS = Path(__file__).resolve().parent
PACKAGES = ASSETS.parent.parent / "node_modules" / "@fontsource-variable"
INSTANCES = (
    ("geist", "Geist-Regular.ttf", 400),
    ("geist", "Geist-Medium.ttf", 500),
    ("geist", "Geist-Semibold.ttf", 600),
    ("geist-mono", "GeistMono-Regular.ttf", 400),
    ("geist-mono", "GeistMono-Medium.ttf", 500),
)


def pair_advance(lookup, left, right):
    for position in lookup.SubTable:
        if left not in position.Coverage.glyphs:
            continue
        if position.Format == 1:
            pairs = position.PairSet[position.Coverage.glyphs.index(left)].PairValueRecord
            for pair in pairs:
                if pair.SecondGlyph == right:
                    return pair.Value1.XAdvance
        else:
            left_class = position.ClassDef1.classDefs.get(left, 0)
            right_class = position.ClassDef2.classDefs.get(right, 0)
            return position.Class1Record[left_class].Class2Record[right_class].Value1.XAdvance
    return 0


def copy_ascii_kerning(font):
    """Give ab_glyph the same pair positioning Chrome reads from GPOS."""
    gpos = font["GPOS"].table
    features = [item.Feature for item in gpos.FeatureList.FeatureRecord if item.FeatureTag == "kern"]
    if not features:
        return

    lookups = [gpos.LookupList.Lookup[index] for feature in features for index in feature.LookupListIndex]
    glyphs = sorted({name for code, name in font.getBestCmap().items() if 0x20 <= code <= 0x7E})
    kerning = {}
    for left in glyphs:
        for right in glyphs:
            advance = sum(pair_advance(lookup, left, right) for lookup in lookups)
            if advance:
                kerning[left, right] = advance

    kern = KernTable_format_0()
    kern.version = 0
    kern.coverage = 1
    kern.kernTable = kerning
    table = newTable("kern")
    table.version = 0
    table.kernTables = [kern]
    font["kern"] = table


def main():
    for family, destination, weight in INSTANCES:
        source = PACKAGES / family / "files" / f"{family}-latin-wght-normal.woff2"
        with TTFont(source, recalcTimestamp=False) as font:
            instantiateVariableFont(font, {"wght": weight}, inplace=True)
            copy_ascii_kerning(font)
            font.flavor = None
            font.save(ASSETS / destination)


if __name__ == "__main__":
    main()
