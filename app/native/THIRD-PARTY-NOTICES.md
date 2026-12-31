# Native preview notices

TwinTunnel remains licensed under the [MIT License](../../LICENSE). Its preview uses the existing TwinTunnel icon and the following libraries.

| Component | License |
| --- | --- |
| eframe, egui, egui-winit, egui_glow, ecolor, emath, epaint | MIT or Apache 2.0 |
| winit, glutin | Apache 2.0 |
| glow | MIT, Apache 2.0 or Zlib |
| tray-icon and muda (Tauri Programme within the Commons Conservancy) | MIT or Apache 2.0 |
| serde_json, image and windows-sys | MIT or Apache 2.0 |
| Geist and Geist Mono | [OFL 1.1](assets/geist-OFL.txt) ([Geist Mono notice](assets/geist-mono-OFL.txt)) |

The exact versions and transitive dependencies are in [Cargo.lock](Cargo.lock). The Windows build also includes crates licensed under the Boost Software License 1.0, ISC and Unicode License v3. See each dependency's source for its license and copyright notices.

The default egui fonts are bundled by `epaint_default_fonts`. Their notices are included here.

- [Ubuntu Light](licenses/Ubuntu-Light.txt), Ubuntu Font Licence 1.0
- [Noto Emoji](licenses/Noto-Emoji.txt), SIL Open Font License 1.1
- [Hack](licenses/Hack-Regular.txt), MIT with DejaVu and Bitstream Vera notices
- [Emoji Icon](licenses/Emoji-Icon.txt), MIT
