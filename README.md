<p align="center">
  <img src=".github/assets/twintunnel-hero.svg" width="100%" alt="TwinTunnel">
</p>

<p align="center">
  <strong>Download one file over multiple internet connections.</strong><br>
  Combine Ethernet and Wi-Fi on Windows, or Wi-Fi and mobile data on Android.
</p>

<p align="center">
  <a href="https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.3.0-beta.1"><img src="https://img.shields.io/badge/download-v0.3.2_beta-ff2e88?style=for-the-badge" alt="Download TwinTunnel v0.3.2 public beta"></a>
  <a href="https://github.com/Yannam-Builds/TwinTunnel/issues"><img src="https://img.shields.io/badge/report-an_issue-24292f?style=for-the-badge&amp;logo=github&amp;logoColor=white" alt="Report an issue on GitHub"></a>
</p>

<p align="center">
  <a href="https://github.com/Yannam-Builds/TwinTunnel/releases"><img src="https://img.shields.io/github/downloads/Yannam-Builds/TwinTunnel/total?color=ff2e88&amp;label=downloads" alt="Total release downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-3C8D72" alt="MIT license"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Windows-x64-4d8edb" alt="Windows x64"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Android_10%2B-arm64-3C8D72" alt="Android 10+ arm64"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Extension-Chrome_%2F_Edge_%2F_Firefox-6c647a" alt="Browser extension for Chrome, Edge and Firefox"></a>
</p>

<p align="center">
  <a href="#download-and-install">Setup</a>
  &nbsp; · &nbsp; <a href="#screenshots">Screenshots</a>
  &nbsp; · &nbsp; <a href="#features">Features</a>
  &nbsp; · &nbsp; <a href="#security-and-privacy">Security</a>
  &nbsp; · &nbsp; <a href="#build">Build</a>
</p>

![Windows Overview with a live traffic chart, two connected networks and their exit locations](.github/assets/screenshots/overview.png)

TwinTunnel sends each new connection over an eligible network and keeps it there. When a server supports **byte ranges**, TwinTunnel can request different parts of the same file over different networks, then put them together on disk. Torrents can spread peer connections across the same routes. A single video stream or game connection still uses one network.

## Download and install

| Platform | Public beta | Package |
| --- | --- | --- |
| **Windows** · x64 | 0.3.2 | [Installer](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/TwinTunnel-0.3.2-windows-x64-setup-unsigned.exe) &nbsp;·&nbsp; [Portable ZIP](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/TwinTunnel-0.3.2-windows-x64-portable-unsigned.zip) |
| **Android** · arm64, Android 10+ | 0.3.2 | [Signed APK](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/TwinTunnel-0.3.2-android-arm64.apk) |
| **Browser extension** · Windows | 1.1.1 | [Chrome or Edge](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/twintunnel-extension-chrome-1.1.1.zip) &nbsp;·&nbsp; [Firefox](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/twintunnel-extension-firefox-1.1.1.zip) |

**The Windows packages are unsigned.** Windows may show an unknown-publisher warning. Compare your download with [SHA256SUMS.txt](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/SHA256SUMS.txt) before opening it.

[Source for 0.3.2](https://github.com/Yannam-Builds/TwinTunnel/releases/download/v0.3.0-beta.1/TwinTunnel-0.3.2-source.zip) &nbsp; · &nbsp; [Import your search providers](#search-providers)

### First download

1. Open **Networks** and add two connections. Give each a WireGuard profile or use Cloudflare WARP. Wait until both show **Connected**.
2. Open **Downloads**, paste a link and choose **All networks** or select the connections you want. Check the destination and start the transfer.
3. Watch the colored progress bar. Each color shows one network’s share. If a link joins late, Android can use it for the remaining parts of a range download.

## Screenshots

### Android

<p align="center">
  <a href=".github/assets/screenshots/android/01-overview.png"><img src=".github/assets/screenshots/android/01-overview.png" width="31%" alt="Android Overview showing combined Wi-Fi and mobile traffic"></a>&nbsp;
  <a href=".github/assets/screenshots/android/02-networks.png"><img src=".github/assets/screenshots/android/02-networks.png" width="31%" alt="Android Networks showing two connected VPN profiles"></a>&nbsp;
  <a href=".github/assets/screenshots/android/03-downloads.png"><img src=".github/assets/screenshots/android/03-downloads.png" width="31%" alt="Android Downloads showing both networks contributing to one file"></a>
</p>
<p align="center"><sub>Overview &nbsp; · &nbsp; Networks &nbsp; · &nbsp; Downloads</sub></p>

### Windows

<p align="center">
  <a href=".github/assets/screenshots/networks.png"><img src=".github/assets/screenshots/networks.png" width="49%" alt="Windows Networks with adapter controls and a speed test"></a>
  <a href=".github/assets/screenshots/whole-pc.png"><img src=".github/assets/screenshots/whole-pc.png" width="49%" alt="Whole PC routing switched off, with an explanation of DNS and routing"></a>
</p>
<p align="center"><sub>Networks &nbsp; · &nbsp; Whole PC</sub></p>

All screenshots use sample data in the app. The speeds and locations illustrate the interface. Select an image to see it full size.

## Features

| What you want to do | How TwinTunnel handles it |
| --- | --- |
| **Combine networks** | Balance connections across available links, keep a backup link in reserve, or choose specific networks for a download. Pin sites to a route and decide whether another route can take over. |
| **Manage large files** | Pause and resume supported downloads, choose a folder each time, schedule transfers and limit simultaneous jobs. Supply a SHA-256 checksum to verify a file. Windows also supports reviewing a single-file Metalink and choosing an HTTPS mirror. |
| **Manage torrents** | Open magnets or `.torrent` files, choose files and priorities, inspect peers and trackers, and set speed and seeding limits. DHT is disabled, so trackerless magnets may find no peers. |
| **Protect a data allowance** | Set a monthly limit per physical connection. Profiles on that connection share the allowance. TwinTunnel stops using it at the limit. Traffic outside TwinTunnel is uncounted, so leave a margin below your carrier cap. |
| **See what each link contributes** | Compare transfer history, upload and download rates, latency and data use. The speed test sends real traffic through active routes and can use substantial mobile data. Desktop location markers estimate network exits. |
| **Route other apps** | On Windows, select an executable or folder, use a SOCKS5 proxy, or enable Whole PC. Android offers Whole phone mode, a built-in browser with route selection, and a local proxy for compatible apps. |

<details>
<summary><strong>Browser extension</strong> · Capture downloads on Windows</summary>

Start TwinTunnel and extract the ZIP for your browser.

- **Chrome or Edge** — Open `chrome://extensions` or `edge://extensions`, enable Developer mode, choose **Load unpacked** and select the extracted directory.
- **Firefox** — Open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on** and select `manifest.json`. Firefox removes temporary add-ons when it restarts.

Open the extension settings, review sharing permissions, pair with the local app and enable capture. An existing approved pairing can be reused. To revoke access, choose **Unpair** while TwinTunnel is running.

</details>

## Search providers

The public app starts with **no search providers**. Under **Search → Search settings**, add a Torznab endpoint from Jackett, Prowlarr or a compatible service. Each user supplies their own API key. A local endpoint refers to the device running TwinTunnel.

Choose **Import ZIP or JSON** on Android or Windows. Both formats carry the same definitions. New entries start disabled. Review the destinations before switching them on. Reimporting the same pack keeps your choices. Use **Export ZIP** or **Export JSON** to move definitions between devices. The export excludes API keys, history and enabled settings. It includes feed addresses, which can reveal private hostnames.

<details>
<summary><strong>Provider file format</strong> · Torznab and catalog compatibility</summary>

A version 1 file can hold up to 32 Torznab addresses. Save the example as `twintunnel-providers.json`, or put that single file at the root of a ZIP. Replace the example address with your service. Use HTTPS for a remote indexer.

```json
{
  "version": 1,
  "providers": [
    { "name": "Example indexer", "url": "https://example.org/torznab/api" }
  ]
}
```

Version 2 adds an optional catalog of search templates. The app checks the catalog against a built-in digest before accepting it. Editing the catalog or using a pack intended for a different build can cause an import error. A website homepage alone cannot act as a Torznab feed. Files and decompressed JSON are limited to 128 KiB. Imports never run code from the file.

</details>

## Security and privacy

- **VPN and direct traffic.** With a VPN configured, automatic routing excludes direct links by default. Allowing direct traffic or explicitly routing an app through a direct link can reveal your regular public IP to destinations and torrent peers. Pausing a VPN does not turn its adapter into a direct route.
- **App boundaries.** With Whole PC off, unselected programs normally use Windows networking unless they use TwinTunnel’s proxy or match a folder rule. Exact executable rules take precedence. Folder detection is best effort. For strict blocking, select the executable and disable fallback. Reconnect existing sessions after changing a rule.
- **DNS.** Tunnel downloads resolve names through their tunnel. Direct HTTP uses system DNS. Windows can still issue DNS queries through physical adapters in Whole PC mode. Do not rely on Whole PC alone to prevent DNS leaks.
- **Browser sessions.** The paired extension talks to a local bridge on loopback. Capture starts off. With permission, authenticated downloads can include matching cookies and the referrer. The app keeps that request context in memory. You may need to resend a link after restarting. Private windows and Firefox containers keep downloads in the browser.
- **Search and external services.** Enabled providers receive your queries. Remote indexers use TwinTunnel’s routes. Local indexers connect directly. Safe mode hides designated adult sources but cannot classify every result. If you send an NZB to a local SABnzbd service, its own routing determines where the traffic goes.
- **Backups and files.** Full backups are unencrypted and may contain private WireGuard keys, settings and download history. Keep them private. A checksum can detect a mismatch against a trusted digest. It cannot establish that an unknown file is safe to open.

## Build

<details>
<summary><strong>Windows and Linux</strong> · Rust desktop, optional web UI and browser extensions</summary>

Use Rust, Node.js 24 and Python 3. Windows needs the x64 MSVC toolchain and WebView2 for the web interface. Ubuntu 24.04 needs these packages.

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libxdo-dev
```

From the repository root, build the frontend in the same checkout as the executable.

```sh
cd app
npm ci
npm run build
cd ..
cargo build --locked --release -p twintunnel --bin twintunnel
python3 extension/build.py
cargo test --locked -p ttcore --features search --lib
cargo test --locked -p ttsearch --lib
```

On Windows use `python` if needed. For an unsigned local test installer, put NSIS on PATH and run `python scripts/package-release.py windows target/release/twintunnel.exe release-assets --test-only`.

</details>

<details>
<summary><strong>Android</strong> · Kotlin, Compose and the shared Rust engine</summary>

Use JDK 17 or later, Android SDK 34 and NDK 27. Set `ANDROID_NDK_HOME` to the NDK installation. In a shell with the matching NDK toolchain, run the following from the repository root.

```sh
rustup target add aarch64-linux-android
bash android/build-rust.sh
cd android
bash ./gradlew :app:assembleDebug
```

The debug APK is written to `android/app/build/outputs/apk/debug`. Keep release signing properties and the keystore outside version control.

</details>

## Credits

[qBittorrent](https://www.qbittorrent.org/) inspired the torrent controls, [net-merge](https://github.com/net-merge/net-merge) the traffic balancing, and [Plexo](https://github.com/anmolkapil/plexo) the parallel downloader and browser handoff. The optional search adapters draw on [TorrentSearch](https://github.com/prajwalch/TorrentSearch). Globe data comes from [Natural Earth](https://www.naturalearthdata.com/).

[MIT license](LICENSE) &nbsp; · &nbsp; [Third-party notices](installer/THIRD-PARTY-NOTICES.txt)
