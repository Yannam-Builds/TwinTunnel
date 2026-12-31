TwinTunnel
==========

Combines your internet connections (for example college Ethernet and your phone over USB
tethering) while keeping each one inside its own VPN tunnel.

Why a normal VPN app stops merging: it builds one tunnel, and that tunnel's encrypted packets
leave through one connection. Everything inside it then rides that one line. TwinTunnel gives
every connection its own tunnel and spreads new connections across the tunnels.

FIRST RUN
1. Close Cloudflare WARP, Surfshark and any other VPN app, plus Plexo or net-merge.
2. Plug in Ethernet and turn on USB tethering on your phone.
3. Networks -> Add network. Pick the Ethernet connection and "Free Cloudflare WARP".
4. Add network again for the phone's connection (often called "Remote NDIS" or "Ethernet 2").
   It gets its own free WARP account.
5. Both cards should say Connected within a few seconds.

USING IT
- Downloads: paste a link or magnet, or open a .torrent. Files are fetched in pieces over all
  networks at once; torrent peers spread across the tunnels. Trackers are contacted through the
  tunnels too.
- Whole PC: routes every app (browser, games, Steam) through the tunnels. It needs administrator
  rights. Windows can remember your permission when the installation is protected.
- Other apps: anything with a SOCKS5 proxy setting (qBittorrent) can use 127.0.0.1:1080.
- Hover over any button, switch or menu entry to see what it does.

GOOD TO KNOW
- A single connection never goes faster than one network. Many connections add up: torrents,
  segmented downloads, Steam.
- WARP and Surfshark have no port forwarding, so other torrent peers can't connect to you.
  Downloads still work; seeding is slower.
- While you have a VPN network, automatic routing uses VPN networks unless you allow direct
  traffic in Settings. Program rules can also select a network that uses your real IP.
- Settings and VPN keys are kept in %APPDATA%\app.twintunnel. Uninstalling leaves them, so a
  reinstall keeps your networks. Delete that folder to remove them.
- Closing the window keeps TwinTunnel running in the tray. Quit from the tray icon.
