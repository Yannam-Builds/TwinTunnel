"""Package the built x64 desktop binary for the selected platform."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory
import zipfile

ROOT = Path(__file__).resolve().parents[1]
INSTALLER = ROOT / "installer"
VERSION = json.loads((ROOT / "app/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))["version"]
EXTENSION_VERSION = json.loads((ROOT / "extension/manifest.base.json").read_text(encoding="utf-8"))["version"]


def package_windows(binary, output, workspace):
    shutil.copy2(binary, workspace / "twintunnel.exe")
    for name in ("wintun.dll", "wintun-LICENSE.txt"):
        shutil.copy2(ROOT / "vendor-bin" / name, workspace / name)
    for name in ("LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "README.txt"):
        shutil.copy2(INSTALLER / name, workspace / name)
    for browser in ("chrome", "firefox"):
        shutil.copytree(ROOT / "extension/dist" / browser, workspace / "extension" / browser)
        shutil.copy2(ROOT / "extension/dist" / f"twintunnel-extension-{browser}-{EXTENSION_VERSION}.zip", output)

    portable = f"TwinTunnel-{VERSION}-windows-x64-portable"
    with zipfile.ZipFile(output / f"{portable}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(workspace.rglob("*")):
            if path.is_file():
                archive.write(path, (Path(portable) / path.relative_to(workspace)).as_posix())

    for name in ("twintunnel.nsi", "twintunnel.ico"):
        shutil.copy2(INSTALLER / name, workspace / name)
    (workspace / "out").mkdir()
    makensis = shutil.which("makensis")
    if makensis is None:
        raise SystemExit("Install NSIS and put makensis on PATH.")
    define = "/DOUTDIR=out" if Path(makensis).suffix.lower() == ".exe" else "-DOUTDIR=out"
    subprocess.run([makensis, define, "twintunnel.nsi"], cwd=workspace, check=True)
    shutil.copy2(workspace / "out" / f"TwinTunnel-{VERSION}-setup.exe", output)


def package_linux(binary, output, workspace):
    name = f"TwinTunnel-{VERSION}-linux-x64"
    with tarfile.open(output / f"{name}.tar.gz", "w:gz") as archive:
        archive.add(binary, f"{name}/twintunnel")
        archive.add(ROOT / "LICENSE", f"{name}/LICENSE")
        archive.add(INSTALLER / "THIRD-PARTY-NOTICES.txt", f"{name}/THIRD-PARTY-NOTICES.txt")

    for path in ("DEBIAN", "usr/bin", "usr/share/applications", "usr/share/doc/twintunnel",
                 "usr/share/icons/hicolor/128x128/apps"):
        (workspace / path).mkdir(parents=True)
    shutil.copy2(binary, workspace / "usr/bin/twintunnel")
    shutil.copy2(ROOT / "app/src-tauri/icons/128x128.png", workspace / "usr/share/icons/hicolor/128x128/apps/twintunnel.png")
    shutil.copy2(ROOT / "LICENSE", workspace / "usr/share/doc/twintunnel/copyright")
    shutil.copy2(INSTALLER / "THIRD-PARTY-NOTICES.txt", workspace / "usr/share/doc/twintunnel")
    (workspace / "usr/share/applications/twintunnel.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=TwinTunnel\nExec=twintunnel %u\n"
        "Icon=twintunnel\nTerminal=false\nCategories=Network;\n"
        "MimeType=application/x-bittorrent;x-scheme-handler/magnet;x-scheme-handler/twintunnel;\n",
        encoding="utf-8",
    )
    (workspace / "DEBIAN/control").write_text(
        f"Package: twintunnel\nVersion: {VERSION}\nArchitecture: amd64\nSection: net\nPriority: optional\n"
        "Maintainer: TwinTunnel contributors <102364239+Yannam-Builds@users.noreply.github.com>\n"
        "Depends: libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1, xdg-utils\n"
        "Homepage: https://github.com/Yannam-Builds/TwinTunnel\n"
        "Description: Combine desktop network connections through WireGuard tunnels\n",
        encoding="utf-8",
    )
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", workspace, output / f"twintunnel_{VERSION}_amd64.deb"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("windows", "linux"))
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="twintunnel-package-") as temp_dir:
        package = package_windows if args.platform == "windows" else package_linux
        package(binary, output, Path(temp_dir))


if __name__ == "__main__":
    main()
