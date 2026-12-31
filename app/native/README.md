# TwinTunnel r12 on Windows

This build includes two ways to open the Rust interface. They share the same screen code.

- **Open TwinTunnel** launches the Rust interface with the installed engine and queue. Changes here affect real downloads, networks and settings. This window accepts downloads from the browser and Explorer and shows browser pairing prompts. If the Rust window fails to start, the desktop can open the WebView as a fallback.
- **twintunnel-native-preview.exe** is a separate development build with in-memory sample data. It simulates transfers and network changes. Closing its window discards the sample session. Use **Open preview** to start another session or **Quit preview** to exit. This demo cannot establish how the live app routes traffic.

## Appearance and torrent details

In **Settings → Appearance**, pick **Midnight** for the black background, Nunito text and narrow icon rail. **Classic** keeps the labeled sidebar and Geist. A new desktop starts in Midnight. You can switch between themes in the same window and TwinTunnel remembers your choice.

On **Overview**, the live speed counters ease between one-second readings and the history scrolls by elapsed time. Select **Check locations** to send a small HTTPS request to Cloudflare through each connected route. The map uses the chart colors and shows the approximate exit country Cloudflare reports. The list also shows countries on the far side of the globe. Use **Settings → Recent activity** for recent events.

In **Downloads**, click a torrent name. **Overview** shows progress, network shares, transfer speeds and pieces. **Peers** shows individual connections. The globe in these two views estimates countries locally using [bundled tables](assets/README.md#peer-globe). Green marks downloads and blue marks uploads. Hover a marker to pause rotation and see the country totals. The counts include connected peers the map cannot place. Reduced motion stops the rotation. No lookup service receives peer addresses.

## Open a Metalink

Use **Downloads → Open file** or drop a local .meta4 file. Check the filename, destination, networks, mirror and SHA-256 before starting. Use manifests from a trusted source. A matching checksum only confirms that the file matches the manifest.

The reader accepts one file with a plain filename and a whole-file SHA-256. It limits manifests to 1 MiB, four levels of XML, 32 HTTPS mirrors and 8,192 piece hashes. TwinTunnel uses the selected mirror and verifies the completed file. Automatic mirror switching and piece repair are outside this version. See the [component review](REUSE.md).

## Selecting programs

With Whole PC off, enable rules only for the applications you want to route. Use **Refresh** to update the running list. Processes with the same executable path appear once. **Browse EXE** also works when the program is closed. Pick helper executables individually if they need a tunnel. Applications that use the TwinTunnel proxy explicitly still use it.

An enabled executable rule wins over an enabled folder rule. The most specific matching folder wins when multiple folders overlap. Disabling a narrow rule allows any broader enabled rule to apply. A folder covers executables stored inside it and its subfolders. Launching an external program from that folder does not include it. Linked folders, drive roots and network shares are excluded.

Old rules can still contain a flag for including programs they launch. The engine ignores that flag when choosing a route. If an update moves a program to a new version folder, select the new executable. For strict blocking choose the exact executable, disable fallback and check the app for firewall warnings. Folder blocking relies on discovering running programs, so it can miss early connections from a new executable that binds to a physical adapter.

## Reading routing decisions

Look for **App routing decision** in the local rotating log at `%APPDATA%\app.twintunnel\twintunnel.log`. An adapter counter alone cannot distinguish a direct connection from a VPN connection. For a useful comparison, inspect new connections after the rules are active.

- `process`, `pid` and `proto` identify the executable, process and protocol when Windows provides them.
- `mode`, `rule_scope`, `rule_id` and `ignored_parent_rule_id` distinguish an explicit match from a legacy ancestor that was ignored.
- `transport=os_direct` means forwarding through the OS route. `vpn` means a tunnel, and `link_direct` means a selected connection without a tunnel. The decision and reason also cover blocked or failed attempts.

These events omit destinations, full program paths and keys. Repeated decisions are suppressed for 15 seconds and events are rate limited. They identify app routes, not which page inside a browser opened a connection. Treat the logs as private. Old logs cannot reconstruct earlier app decisions.

## Closing and quitting

Closing the window leaves routing active in the tray. **Quit** starts removing the capture routes before waiting for downloads to save. After Windows confirms removal and releases the firewall session, TwinTunnel asks Windows to close previously captured IPv4 TCP connections that still belong to a selected app. Each app decides when to reconnect. UDP and IPv6 connections are left to the app.

Check the local log for **Capture routes checked after shutdown**, **Released per-app firewall protection** and **Formerly captured TCP sockets checked for reconnect**. The last entry only appears when there are eligible records to check. A successful cleanup does not prove a particular app reconnected. During an update or restart, the firewall session stays active until process exit.

## Build and check

From this directory with Rust MSVC, build the standalone demo with the commands below.

```powershell
cargo test --locked --release
cargo build --locked --release
.\target\release\twintunnel-native-preview.exe --smoke
```

Use the equivalent path under CARGO_TARGET_DIR if set. Launch with --tray for the idle tray supervisor. The demo has its own Cargo workspace. The Windows desktop build uses the main workspace and includes the native-ui feature by default. Follow the [desktop build instructions](../../README.md#build).

## Rendering and validation

The native window asks OpenGL for VSync during motion and can wait for input between updates. The live window receives snapshots over an in-process channel once per second while visible. Minimizing pauses polling. Closing releases the renderer. The standalone tray supervisor runs without the engine, so measure it separately.

For release validation, verify live routing, Windows dialogs, keyboard navigation, browser handoff, queue recovery, frame presentation and tray usage with the engine running on a disposable profile.
