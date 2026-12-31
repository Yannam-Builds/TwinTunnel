"""Build the offline globe assets from Natural Earth and IP location CSV files.

Run with the input directory containing land.geojson, countries.geojson,
v4.csv and v6.csv. Output is written beside this script.
"""

import argparse
import csv
import ipaddress
import json
import math
import struct
from pathlib import Path


def features(path):
    return json.loads(path.read_text(encoding="utf-8"))["features"]


def country_labels(path, output):
    countries = {}
    for feature in features(path):
        properties = feature["properties"]
        code = properties["ISO_A2_EH"]
        lon, lat = properties["LABEL_X"], properties["LABEL_Y"]
        if len(code) == 2 and code.isalpha() and -180 <= lon <= 180 and -90 <= lat <= 90:
            countries[code] = (lat, lon, properties["NAME_LONG"])
    lines = [
        f"{code}\t{lat:.6f}\t{lon:.6f}\t{name}\n"
        for code, (lat, lon, name) in sorted(countries.items())
    ]
    assert 0 < len(lines) < 256
    (output / "countries.tsv").write_text("".join(lines), encoding="utf-8", newline="\n")
    return {code: index for index, code in enumerate(sorted(countries), 1)}


def ring_contains(ring, x, y):
    inside = False
    for (ax, ay), (bx, by) in zip(ring, ring[1:]):
        if (ay > y) != (by > y) and x < ax + (bx - ax) * (y - ay) / (by - ay):
            inside = not inside
    return inside


def land_dots(path, output):
    polygons = []
    for feature in features(path):
        geometry = feature["geometry"]
        shapes = geometry["coordinates"]
        for polygon in shapes if geometry["type"] == "MultiPolygon" else [shapes]:
            shell, *holes = polygon
            xs, ys = zip(*shell)
            polygons.append((min(xs), min(ys), max(xs), max(ys), shell, holes))

    base = bytearray()
    detail = bytearray()
    bands = 224
    for row in range(bands):
        lat = -90 + (row + 0.5) * 180 / bands
        lat_radians = math.radians(lat)
        equator_distance = math.cos(lat_radians)
        count = 2 * max(1, round(bands * equator_distance))
        for col in range(count):
            lon = -180 + ((col + 0.5 * (row % 2)) / count) * 360
            if not any(
                left <= lon <= right and bottom <= lat <= top
                and ring_contains(shell, lon, lat)
                and not any(ring_contains(hole, lon, lat) for hole in holes)
                for left, bottom, right, top, shell, holes in polygons
            ):
                continue
            lon_radians = math.radians(lon)
            xyz = (
                equator_distance * math.sin(lon_radians),
                math.sin(lat_radians),
                equator_distance * math.cos(lon_radians),
            )
            # Keep one quarter of the grid as the staggered base used by compact globes.
            dots = base if row % 2 == 0 and col % 2 == (row // 2) % 2 else detail
            dots.extend(struct.pack("<hhh", *(round(component * 32767) for component in xyz)))
    # Little-endian base point count, then packed XYZ triplets for the base and detail.
    (output / "land.bin").write_bytes(struct.pack("<I", len(base) // 6) + base + detail)


def country_ranges(path, countries):
    previous = None
    with path.open(newline="", encoding="utf-8") as source:
        for start, end, code in csv.reader(source):
            start = int(ipaddress.ip_address(start))
            end = int(ipaddress.ip_address(end))
            country = countries.get(code, 0)
            if previous is not None:
                old_start, old_end, old_country = previous
                assert old_end < start, f"Overlapping or unsorted inputs at {start}"
                if old_end + 1 == start and old_country == country:
                    previous = old_start, end, country
                    continue
                yield previous
            assert start <= end
            previous = start, end, country
    if previous is not None:
        yield previous


def ip_table(path, output, countries, width, shift):
    # Each record starts a run of country IDs. ID zero marks a gap.
    # IPv6 uses complete /48 blocks. Blocks containing gaps or mixed
    # countries are omitted instead of assigning a speculative location.
    limit = 1 << (width * 8)
    last_end = 0
    data = bytearray()

    def record(start, country):
        data.extend(start.to_bytes(width, "big"))
        data.append(country)

    for start, end, country in country_ranges(path, countries):
        if not country:
            continue
        first = (start + (1 << shift) - 1) >> shift
        after = (end + 1) >> shift
        if first >= after:
            continue
        if first != last_end:
            record(last_end, 0)
        record(first, country)
        last_end = after
    if last_end < limit:
        record(last_end, 0)
    output.write_bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    source = parser.parse_args().source
    output = Path(__file__).resolve().parent
    countries = country_labels(source / "countries.geojson", output)
    land_dots(source / "land.geojson", output)
    ip_table(source / "v4.csv", output / "ipv4.bin", countries, width=4, shift=0)
    ip_table(source / "v6.csv", output / "ipv6.bin", countries, width=6, shift=80)


if __name__ == "__main__":
    main()
