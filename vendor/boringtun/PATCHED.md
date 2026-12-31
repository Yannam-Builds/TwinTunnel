# TwinTunnel changes to boringtun 0.7.1 (BSD-3-Clause)

- `src/noise/timers.rs`: the "sent data but heard nothing for KEEPALIVE + REKEY_TIMEOUT" re-handshake is
  counted from the first unanswered data packet (`first_unanswered`; keepalives don't count, peers never answer them), as in the WireGuard paper. Upstream compares
  against the last packet received, so the first packet after any 15 s quiet spell triggered a handshake
  immediately (seen on Cloudflare WARP, which sends no passive keepalives).
- `src/lib.rs`: `#![allow(deprecated)]` for upstream's use of ring's deprecated constant-time compare.
