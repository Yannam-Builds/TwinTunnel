# Native Geist fonts

The Rust UI uses static TrueType instances of the same Latin Geist and Geist Mono variable fonts bundled by the WebView. Geist is instantiated at 400, 500 and 600. Geist Mono is instantiated at 400 and 500. Their OFL notices are alongside the assets.

From the repository root, run `py app/native/assets/generate.py` using Python with fontTools and Node on PATH. The script reads the installed Fontsource WOFF2 files under `app/node_modules`, uses Node’s built-in Brotli decoder, and instantiates each weight locally. It also mirrors the original GPOS kerning for ASCII into a legacy `kern` table, which egui’s rasterizer can read. The glyph outlines are unchanged. Neither Latin source has an `ss01` lookup, so the WebView’s request for that feature has no effect on these fonts.

The Rust layout applies the WebView’s letter spacing alongside the chosen face and weight.

## Midnight type

The Midnight theme uses Nunito 400, 500 and 700 from the Latin weight axis in [Fontsource Variable Nunito 5.3.1](https://cdn.jsdelivr.net/npm/@fontsource-variable/nunito@5.3.1/files/nunito-latin-wght-normal.woff2). The source SHA-256 is BA344451EAB25B217A165363B1982048A5E5830A0DAF36577973955A04CAC793. The static TTFs use the same fontTools instancing and ASCII pair positioning procedure as Geist. The Nunito OFL is in this folder. Both themes use Geist Mono for numerical data.

## Peer globe

The Rust renderer uses local data only. Peer locations are country estimates for public IP ranges. A marker shows a country label point, not a peer’s physical address. VPNs and hosting providers can put peers in a different country. Unmatched ranges, small territories missing from this map and mixed IPv6 blocks remain unknown. The preview uses synthetic locations for example peers.

To regenerate the tables, put these inputs in a separate folder, then run *py app/native/assets/atlas/generate.py INPUT_DIRECTORY* from the repository root. The downloads below are moving snapshots. Compare hashes before expecting a byte-identical build.

| Input | Source | SHA-256 |
| --- | --- | --- |
| land.geojson | [Natural Earth 110m land](https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_110m_land.geojson) | 9E0729EE253CA7D7A5C4AE9395FB1902264C5377C52E224D13DD85010E2835D9 |
| countries.geojson | [Natural Earth 110m countries](https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_110m_admin_0_countries.geojson) | 6866C877D39CBA9C357620878839B336D569F8C662D3CFAB4CB1DBE2D39C977F |
| v4.csv | [user-country IPv4](https://github.com/sapics/ip-location-db/releases/download/latest/user-country-ipv4.csv) | EAAB696097A240191A6D2B2104C23DA120ABC8D54951412A3518B8E852574E5E |
| v6.csv | [user-country IPv6](https://github.com/sapics/ip-location-db/releases/download/latest/user-country-ipv6.csv) | C48C758AF87A55998C23375BC554DC8FDC4CC9469DAABDC440D3D72D183E954F |

[Natural Earth](https://www.naturalearthdata.com/about/terms-of-use/) places its map data in the public domain. [sapics/ip-location-db](https://github.com/sapics/ip-location-db#readme) lists the user-country tables under [ODC PDDL 1.0](https://opendatacommons.org/licenses/pddl/1-0/). Keep the generated tables and country label file together because they share a numeric index.
