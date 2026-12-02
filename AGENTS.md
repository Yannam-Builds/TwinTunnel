# TwinTunnel development

- Keep the app light and reuse existing dependencies.
- Give every interactive UI control a tooltip that explains its action, on hover for desktop and on long press for Android.
- Preserve settings across restarts and avoid repeat Windows administrator prompts.
- Keep local WireGuard profiles, keys, settings and backups out of logs, patches and commits. Keep Android signing keys and properties out of Git.
- Check the app's documented data folder first. Ask before searching AppData more widely.
- Keep the MIT license and third-party notices current. Avoid GPL dependencies.
- Keep Android on Compose Foundation and reuse the platform JSON APIs.
- Don't register real WARP accounts in automated tests. Observe the device before testing with adb and leave locked devices alone.
- Use [README.md](README.md) for build and test commands.
