#!/usr/bin/env python3
"""Builds dist/chrome and dist/firefox (and the .zip of each). No dependencies."""
import json, shutil, zipfile
from pathlib import Path

root = Path(__file__).parent
out = root / "dist"
shutil.rmtree(out, ignore_errors=True)
base = json.loads((root / "manifest.base.json").read_text())
manifests = {
    "chrome": {**base, "minimum_chrome_version": "123", "background": {"service_worker": "background.js"}},
    "firefox": {
        **base,
        "background": {"scripts": ["common.js", "background.js"]},
        "browser_specific_settings": {"gecko": {
            "id": "extension@twintunnel.app",
            "strict_min_version": "121.0",
            # The companion application is outside the browser, even on loopback.
            "data_collection_permissions": {"required": ["browsingActivity", "websiteContent", "authenticationInfo"]},
        }},
    },
}
for name, manifest in manifests.items():
    d = out / name
    d.mkdir(parents=True)
    for f in (root / "src").iterdir():
        shutil.copy(f, d / f.name)
    shutil.copytree(root / "icons", d / "icons")
    shutil.copytree(root / "fonts", d / "fonts")
    shutil.copy(root.parent / "LICENSE", d / "LICENSE")
    (d / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    z = out / f"twintunnel-extension-{name}-{base['version']}.zip"
    with zipfile.ZipFile(z, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for f in sorted(d.rglob("*")):
            if f.is_file():
                zf.write(f, f.relative_to(d).as_posix())
    print(name, z.name, z.stat().st_size // 1024, "KB")
