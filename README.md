<p align="center">
  <img src=".github/assets/twintunnel-hero.svg" width="100%" alt="TwinTunnel">
</p>

<p align="center">
  <a href="https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.3.0-beta.1"><img src="https://img.shields.io/badge/download-v0.3.0%20beta-f2f4f6?style=for-the-badge" alt="Download TwinTunnel 0.3.0 beta"></a>
</p>

<p align="center">
  <a href="https://github.com/Yannam-Builds/TwinTunnel/actions/workflows/ci.yml"><img src="https://github.com/Yannam-Builds/TwinTunnel/actions/workflows/ci.yml/badge.svg?branch=main" alt="Desktop CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-3C8D72" alt="MIT license"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Windows-x64-4d8edb" alt="Windows x64"></a>
  <a href="#download-and-install"><img src="https://img.shields.io/badge/Android-arm64%20preview-6c647a" alt="Android arm64 preview"></a>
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

[TwinTunnel 0.3.0 Beta 1](https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.3.0-beta.1) is available for Windows x64 with extension 1.1.1. Find the Android preview and the previous Windows build on the [v0.1.1 release page](https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.1.1).

| Download | What to use it for |
| --- | --- |
| Windows x64 0.3.0 beta | Installer for Program Files or portable ZIP with Wintun and the extensions. The optional web interface uses WebView2. |
| Android preview | APK for arm64 phones on Android 10 or later. Uses Wi-Fi and mobile data, with an in-app browser and optional Whole phone mode. |
| Browser extension 1.1.1 | Separate ZIPs for Chromium and Firefox. Run TwinTunnel on the same PC. |

The Windows Beta 1 application and installer are unsigned. Check the SHA-256 sums on the release page before running them. Stable Windows packaging requires timestamped signatures on the application and installer. The older Linux preview packages are available from the [v0.1.0 release](https://github.com/Yannam-Builds/TwinTunnel/releases/tag/v0.1.0).

## Browser extension

New Windows installers put TwinTunnel in %ProgramFiles%\TwinTunnel and keep settings in %APPDATA%\app.twintunnel. On upgrade, load the unpacked extension again from its new folder under %ProgramFiles%\TwinTunnel\extension. Settings → Browser extension shows the exact Chrome and Firefox folders.

- **Chrome or Edge.** Extract the Chromium ZIP, open `chrome://extensions` or `edge://extensions`, enable Developer mode, then choose **Load unpacked** and select the extracted directory.
- **Firefox.** Extract the Firefox ZIP, open `about:debugging#/runtime/this-firefox`, choose **Load Temporary Add-on**, and select `manifest.json`. Firefox removes temporary add-ons when it restarts.

Start TwinTunnel and review cookie and referrer sharing in extension settings. First-time setup requires pairing. An approved pairing can be reused on the same browser profile. Older pairings may need consent. Capture defaults to off for new users. Private windows and Firefox containers keep their downloads in the browser. Choose Unpair with the app running to revoke access. The extension sends supported download links to a local bridge on `127.0.0.1`. For authenticated downloads it can send matching cookies and the request referrer to the desktop app. The app keeps that request context in memory, so a resumed download after restart may need to be sent from the browser again. The release zips are for local installation.

## Search providers

Open Search settings to add a Torznab address and API key from Jackett, Prowlarr or a compatible service. The public edition starts with an empty provider list. Local services are reached directly and remote services use TwinTunnel's routing.

In either desktop interface, use **Export provider ZIP** to share configured names and feed addresses. **Import provider ZIP** restores these definitions as disabled entries. Review each address, enter your own API key and check the connection. For a service hosted on your own computer, each recipient needs their own local instance.

Third-party projects can distribute a ZIP with one file at its root, named **twintunnel-providers.json**. It contains a version and a list of Torznab addresses. For example, a test definition is:

    {"version":1,"providers":[{"name":"Local indexer","url":"http://127.0.0.1:9117/torznab/api"}]}

Provider ZIPs carry data only. They never install a repository or execute provider code. Review the URL and provider's terms before use.

## Usenet

On Windows, choose **Send NZB to SABnzbd** from Downloads. This uses a local SABnzbd service and its NZB key. SABnzbd manages accounts, the queue, repair and unpacking. Its traffic follows its own routing settings.

## Screenshots

![TwinTunnel Overview showing download traffic on two active networks](.github/assets/screenshots/overview.png)

[Networks](.github/assets/screenshots/networks.png) · [Downloads](.github/assets/screenshots/downloads.png) · [Whole PC](.github/assets/screenshots/whole-pc.png) · [Other apps](.github/assets/screenshots/other-apps.png) · [Settings](.github/assets/screenshots/settings.png)

### Android screenshots

| Overview | Networks | Downloads | Whole phone | Settings |
| :---: | :---: | :---: | :---: | :---: |
| <a href=".github/assets/screenshots/android/01-overview.png"><img src=".github/assets/screenshots/android/01-overview.png" width="145" alt="Overview showing two connected networks and their traffic"></a> | <a href=".github/assets/screenshots/android/02-networks.png"><img src=".github/assets/screenshots/android/02-networks.png" width="145" alt="Networks with per-link speed test results"></a> | <a href=".github/assets/screenshots/android/03-downloads.png"><img src=".github/assets/screenshots/android/03-downloads.png" width="145" alt="Downloads with link entry and in-app browser"></a> | <a href=".github/assets/screenshots/android/04-whole-phone.png"><img src=".github/assets/screenshots/android/04-whole-phone.png" width="145" alt="Whole phone routing and local SOCKS5 settings"></a> | <a href=".github/assets/screenshots/android/05-settings.png"><img src=".github/assets/screenshots/android/05-settings.png" width="145" alt="Settings showing download folder, torrent limits, and backup"></a> |

## Features

- **Networks.** Assign a WireGuard profile or create a Cloudflare WARP tunnel for each adapter. Direct connections are optional. Direct HTTP uses system DNS before it binds the connection to an adapter. Selecting a direct network does not pin DNS. Tunnel downloads resolve names through their tunnel.
- **Speed test.** On Windows and Android, open Networks to measure latency, download, and upload per link and together through the configured routes. Download and upload run for eight seconds each and use mobile data when that link is active.
- **Downloads.** Split HTTP downloads into chunks across networks, resume interrupted downloads, and send files from the browser.
- **Torrents.** Open magnets or `.torrent` files, pick files, prioritize downloads, and spread peers across tunnels. UDP-only magnets can ask their trackers for peers before loading the file list. Trackerless magnets may find no peers because DHT is disabled.
- **Whole PC and other apps.** Route across the available networks with Whole PC mode or point individual apps at the local SOCKS5 proxy on `127.0.0.1:1080`.
- **Android browser.** Choose all networks or a specific network in the browser route menu. Use Browse and download or share a link to TwinTunnel.
- **Settings.** Back up or restore the desktop configuration. Backups are unencrypted and can contain WireGuard credentials and download history. Keep them private. On Windows, choose whether to start TwinTunnel at sign-in.

A single connection uses one network. Several connections or chunks can use several networks. When direct traffic is allowed, eligible networks can carry traffic without a tunnel. Windows can still issue DNS queries through physical adapters during Whole PC mode.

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

Build the frontend and extension in the same checkout as the executable. Give each checkout its own Cargo target directory. For a local unsigned Windows test, put NSIS on PATH and run the matching packaging command:

    python scripts/package-release.py windows target/release/twintunnel.exe release-assets --test-only

When building from a checkout that includes the optional personal component, append `--personal` and keep all output private. For a signed build, replace the test flag with the signing wrapper argument shown by the packaging help. The wrapper receives the staged executable and then the installer. Both signatures must be valid, timestamped and from the same signer. Keep signing credentials outside the checkout.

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
