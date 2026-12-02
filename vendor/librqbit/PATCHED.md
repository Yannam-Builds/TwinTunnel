librqbit 9.1.0 (Apache-2.0, https://github.com/ikatson/rqbit), vendored for TwinTunnel with two changes:

1. `SessionOptions::skip_udp_trackers`: drops udp:// trackers before announcing. Set when peers
   go through a SOCKS proxy, because librqbit's UDP tracker client would announce outside it.
2. `TorrentStateLive::add_peer_if_not_seen` is `pub` instead of `pub(crate)`, so peers found by
   the app's own UDP tracker announces (made through the VPN tunnels) can be added.

librqbit-tracker-comms 9.1.0 is vendored next to it (vendor/librqbit-tracker-comms) with one change:

3. The UDP tracker client falls back to an IPv4 socket when IPv6 is unavailable. Unpatched, a
   session can't start at all on a machine with IPv6 switched off.

ipstack 1.0.1 is vendored (vendor/ipstack) with one change to build.rs only: copying wintun.dll
for ipstack's own examples is skipped when `cargo metadata` can't run, which happens when
cross-compiling. The library code is unchanged.

## 1.0.2 additions
- `TorrentStateLive::{ratelimits, file_order, set_file_order, have_pieces}`: per-torrent speed limits, file priority order, piece map.
- `AddTorrentOptions::output_root`: the default per-torrent folder (multi-file torrents get one) under a chosen root, instead of `output_folder`, which puts files loose.
- Paused -> live: if `TorrentStateLive::new` fails the state becomes `Error` (restartable) instead of staying `None` ("bug: torrent in broken None state").

- `src/session.rs` + `Cargo.toml`: on Android the HTTP(S) client uses webpki-root-certs (`tls_certs_only`), because reqwest's rustls-platform-verifier panics there unless it is initialised with a Java context.
