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

## 0.2.0 lighter
- `ConnectionOptions::connector` (`PeerConnector`): the app opens peer connections itself, straight
  into its VPN tunnels, instead of through its own SOCKS proxy on loopback (one copy and one
  loopback TCP connection less per peer). HTTP trackers still use `proxy_url`.

## Smoothness
- `Session::add_torrent` creates the torrent's folder and storage before taking the write lock on
  the torrent list, and looks for a duplicate again once it has it. Making thousands of files under
  that lock froze every other use of the session.
- `FilesystemStorage` opens files on first use (`OpenedFile::new_lazy`) when `overwrite` is set:
  skipped files are never created, except those sharing a piece with a picked one.
- `Session::add_lock`: ids are handed out and used one torrent at a time (two magnets added together
  could get the same id, and the second then the first one's files).
- Live torrents queue and remember at most 2,048 peers. Admission evicts idle entries and cancels
  their retry timers. Active connections stay in the table until their handlers exit.
- Upload requests reserve space through the peer writer. Each peer can queue 512 requests and each
  torrent 8,192. The scheduler skips cancelled requests and reclaims their queue slots under pressure.
- Upload and download limits allow a burst of at least one chunk and wake waiting peers when changed.
- Fast resume discards its saved piece map if a sampled piece cannot be read or fails its hash check.
- Tracker diagnostics omit credentials, full request URLs, and tracker-supplied error text.

## Per-torrent routing

- Peer connections carry the info hash through metadata discovery and file transfers.
  Live peer connections also carry a cancellation token so a previous run can be stopped.
- The session can request an HTTP tracker proxy for each info hash. If the callback fails,
  the tracker stream skips those announces instead of using the default client.
