<p align="center">
  <img src=".github/assets/twintunnel-hero.svg" width="100%" alt="TwinTunnel">
</p>

<p align="center">
  <a href="https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.1.1-alpha.1"><img src="https://img.shields.io/badge/download-v0.1.1--alpha.1-f2f4f6?style=for-the-badge" alt="Download TwinTunnel v0.1.1-alpha.1"></a>
</p>

<p align="center">
  <a href="https://github.com/Yannam-Builds/TwinTunnel/actions/workflows/ci.yml"><img src="https://github.com/Yannam-Builds/TwinTunnel/actions/workflows/ci.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-3C8D72" alt="MIT license"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Windows-x64-4d8edb" alt="Windows x64"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Android-arm64%20preview-6c647a" alt="Android arm64 preview"></a>
  <a href="https://github.com/Yannam-Builds/TwinTunnel/releases"><img src="https://img.shields.io/github/downloads/Yannam-Builds/TwinTunnel/total?label=downloads&amp;color=4d8edb" alt="Total release downloads"></a>
</p>

<p align="center">
  <a href="#download-and-install">Install</a> ·
  <a href="#browser-extension">Browser extension</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#features">Features</a> ·
  <a href="#build">Build</a> ·
  <a href="#credits">Credits</a>
</p>

TwinTunnel uses several internet connections on one device at the same time. Give each network its own WireGuard profile or Cloudflare WARP tunnel, then use those connections for downloads, torrents, or other apps. Each ordinary connection stays on one network. The download manager can fetch different parts of a file in parallel when the server supports range requests.

## Download and install

Get the current builds from [TwinTunnel v0.1.1 Alpha 1](https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.1.1-alpha.1). `SHA256SUMS.txt` covers the release downloads.

| Download | What to use it for |
| --- | --- |
| Windows x64 0.1.1 | Per-user installer with Wintun and the browser extensions. Requires Microsoft Edge WebView2. |
| Android 0.1.1 preview | Signed APK for arm64 phones on Android 10 or later. Uses Wi-Fi and mobile data, with an in-app browser and optional Whole phone mode. |
| Browser extension 1.0.0 | Separate ZIPs for Chromium and Firefox. Run TwinTunnel on the same PC. |

Windows builds are unsigned. The older Linux preview packages are available from the [v0.1.0 release](https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.1.0).

## Browser extension

- **Chrome or Edge.** Extract the Chromium ZIP, open `chrome://extensions` or `edge://extensions`, enable Developer mode, then choose **Load unpacked** and select the extracted directory.
- **Firefox.** Extract the Firefox ZIP, open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on**, and select `manifest.json`. Firefox removes temporary add-ons when it restarts.

Start TwinTunnel before sending a download. The extension sends supported download links to a local bridge on `127.0.0.1`. For authenticated downloads it can send matching cookies and the request referrer to the desktop app. The app keeps that request context in memory, so a resumed download after restart may need to be sent from the browser again. The release zips are for local installation.

## Screenshots

![TwinTunnel Overview showing download traffic on two active networks](.github/assets/screenshots/overview.png)

[Networks](.github/assets/screenshots/networks.png) · [Downloads](.github/assets/screenshots/downloads.png) · [Whole PC](.github/assets/screenshots/whole-pc.png) · [Other apps](.github/assets/screenshots/other-apps.png) · [Settings](.github/assets/screenshots/settings.png)

### Android screenshots

| Overview | Networks | Downloads | Whole phone | Settings |
| :---: | :---: | :---: | :---: | :---: |
| <a href=".github/assets/screenshots/android/01-overview.png"><img src=".github/assets/screenshots/android/01-overview.png" width="145" alt="Overview showing two connected networks and their traffic"></a> | <a href=".github/assets/screenshots/android/02-networks.png"><img src=".github/assets/screenshots/android/02-networks.png" width="145" alt="Networks with per-link speed test results"></a> | <a href=".github/assets/screenshots/android/03-downloads.png"><img src=".github/assets/screenshots/android/03-downloads.png" width="145" alt="Downloads with link entry and in-app browser"></a> | <a href=".github/assets/screenshots/android/04-whole-phone.png"><img src=".github/assets/screenshots/android/04-whole-phone.png" width="145" alt="Whole phone routing and local SOCKS5 settings"></a> | <a href=".github/assets/screenshots/android/05-settings.png"><img src=".github/assets/screenshots/android/05-settings.png" width="145" alt="Settings showing download folder, torrent limits, and backup"></a> |

## Features

- **Networks.** Assign a WireGuard profile or create a Cloudflare WARP tunnel for each adapter. Direct connections are optional.
- **Speed test.** On Windows and Android, open Networks to measure latency, download, and upload per link and together through the configured routes. Download and upload run for eight seconds each and use mobile data when that link is active.
- **Downloads.** Split HTTP downloads into chunks across networks, resume interrupted downloads, and send files from the browser.
- **Torrents.** Open magnets or `.torrent` files, pick files, prioritize downloads, and spread peers across tunnels. UDP-only magnets can ask their trackers for peers before loading the file list. Trackerless magnets may find no peers because DHT is disabled.
- **Whole PC and other apps.** Route across the available networks with Whole PC mode or point individual apps at the local SOCKS5 proxy on `127.0.0.1:1080`.
- **Android browser.** Choose all networks or a specific network in the browser route menu. Use Browse and download or share a link to TwinTunnel.
- **Settings.** Back up or restore the desktop configuration. Backups can contain WireGuard credentials. On Windows, choose whether to start TwinTunnel at sign-in.

A single connection uses one network. Several connections or chunks can use several networks. Windows can still issue DNS queries through physical adapters during Whole PC mode.

## Build

Install Rust, Node.js 24 and Python 3. On Windows, use the x64 MSVC toolchain and NSIS. On Ubuntu 24.04, install the native build dependencies:

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libxdo-dev
```

```sh
cd app
npm ci
npm run build
cd ..
cargo build --locked --release -p twintunnel
python3 extension/build.py
```

For release packages, use `python scripts/package-release.py windows target/release/twintunnel.exe release-assets` on Windows with NSIS on PATH, or `python3 scripts/package-release.py linux target/release/twintunnel release-assets` on Ubuntu. Run the extension build before packaging Windows.

The extension outputs are in `extension/dist/`. Run `cargo test --locked -p ttcore --lib` for core unit tests. WireGuard integration tests use the Go test rig in `rig/fakevpn` and the `WG_TEST_CONF`, `WG_TEST_CONF0` and `WG_TEST_CONF1` environment variables. Generate local test profiles by running the rig. Keep the generated profiles outside Git.

### Build Android

Use JDK 17 or later, Android SDK 34 and NDK 27.2.12479018. Set `ANDROID_NDK_HOME` to the NDK installation. From a shell with the matching NDK toolchain, run:

```sh
rustup target add aarch64-linux-android
bash android/build-rust.sh
cd android
./gradlew assembleDebug
```

The debug APK is written to `android/app/build/outputs/apk/debug` relative to the repo root. A release build uses local signing properties and the corresponding keystore. Keep those files outside version control.

## Credits

- Torrent queues, file priorities, and peer and tracker views were inspired by [qBittorrent](https://www.qbittorrent.org/).
- Per-connection balancing and whole-PC routing were inspired by [net-merge](https://github.com/net-merge/net-merge).
- Parallel downloads across adapters and browser download handoff were inspired by [Plexo](https://github.com/anmolkapil/plexo).

## License

MIT. See [LICENSE](LICENSE) and [third-party notices](installer/THIRD-PARTY-NOTICES.txt).
