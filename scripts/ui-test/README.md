
# TwinTunnel Windows UI testing

The MCP executable opens TwinTunnel's production React UI in a hidden WebView2 window. All model calls use a synthetic fixture. It runs without a VPN engine, proxy, live torrent providers, user settings or desktop input. MCP uses standard input and output and needs no listening socket.

## Build from this checkout

From the repository root, build the production frontend in the app folder with npm ci and npm run build. In a Windows Developer Command Prompt with Cargo on PATH, run the following.

    cargo build --locked --release -p twintunnel --features ui-mcp --bins

To register an MCP server with a client, use the resulting twintunnel-ui-mcp.exe as its command and select stdio. The build feature creates a second executable. The regular twintunnel.exe remains the app entry point.

The server exposes ui_snapshot, ui_navigate, ui_click, ui_type, ui_scroll and ui_stress. Stress profiles cover navigation across all pages, 800 downloads, 3,200 torrent files, 600 search results, eight network cards and delayed state responses.

## Repeat the offline checks

The WebView2 check runs the same tools an MCP client calls.

    node scripts/ui-test/mcp-smoke.mjs target/release/twintunnel-ui-mcp.exe navigation downloads torrent search networks slow_state

The Chromium comparison uses the production renderer and fixture with a temporary local static server, external asset requests blocked, and no desktop window. Set TT_CHROME to a Chromium executable when Chrome is installed at another path. TT_UI_CPU_RATE=3 applies Chrome's CPU slowdown. The results report frame gaps, event-loop timer drift, long tasks and DOM size.

    node scripts/ui-test/bench.mjs app/dist

For a baseline, build the unmodified source from commit cba8a25 in a separate checkout and pass its dist folder to the same command. Baseline torrent stress with 3,200 files can exceed the runner's 30-second per-command timeout.

The source baseline is the local personal R2 bundle at cba8a25. The installed December 11 R4 diagnostic app is a newer binary. Its source was unavailable in the local handoff. Apply or review the source changes against R4 before replacing that installation.
