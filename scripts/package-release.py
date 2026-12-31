"""Package the built x64 desktop binary for the selected platform."""

import argparse
import hashlib
import json
import os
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


WINTUN_SHA256 = "E5DA8447DC2C320EDC0FC52FA01885C103DE8C118481F683643CACC3220DAFCE"


def check_flavor(binary, personal):
    data = binary.read_bytes()
    markers = {flavor for flavor in ("public", "personal")
               if f"TwinTunnel:flavor:{flavor}:v1".encode("ascii") in data}
    expected = "personal" if personal else "public"
    if markers != {expected}:
        raise SystemExit(f"Expected a {expected} binary with an unambiguous TwinTunnel flavor marker.")


def check_checkout(personal):
    # The notices and browser files travel with the binary from this checkout.
    if (ROOT / "search" / "src" / "providers" / "mod.rs").is_file() != personal:
        raise SystemExit("Package from the checkout matching the requested distribution.")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def signature_info(path):
    if os.name != "nt":
        raise SystemExit("Windows packaging requires Windows for Authenticode validation.")
    powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    # Pass paths as data, outside PowerShell source and the command line.
    check = r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$s = Get-AuthenticodeSignature -LiteralPath $env:TT_VERIFY_PATH
if ($s.Status -ne 'Valid' -or $null -eq $s.SignerCertificate) { throw 'Invalid Authenticode signature' }
@{
  name = $s.SignerCertificate.GetNameInfo([System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
  thumbprint = $s.SignerCertificate.Thumbprint
  timestamped = ($null -ne $s.TimeStamperCertificate)
} | ConvertTo-Json -Compress
"""
    result = subprocess.run(
        [powershell, "-NoProfile", "-NonInteractive", "-Command", check],
        env={**os.environ, "PSModulePath": str(powershell.parent / "Modules"), "TT_VERIFY_PATH": str(path)}, stdout=subprocess.PIPE, check=True,
    )
    return json.loads(result.stdout)


def check_wintun(path):
    if sha256(path).upper() != WINTUN_SHA256:
        raise SystemExit("Wintun does not match the reviewed SHA-256 digest.")
    if signature_info(path)["name"] != "WireGuard LLC":
        raise SystemExit("Wintun must be signed by WireGuard LLC.")


def parse_sign_command(value):
    try:
        args = json.loads(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError("Use a JSON array of signing arguments.") from error
    if (not isinstance(args, list) or not all(isinstance(a, str) and a for a in args)
            or args.count("{file}") != 1 or args[0] == "{file}"):
        raise argparse.ArgumentTypeError('Supply a JSON command array with one "{file}" argument.')
    return args


def sign_and_verify(path, command):
    # The signing wrapper owns certificate selection, key access and timestamp service.
    subprocess.run([str(path) if a == "{file}" else a for a in command], check=True)
    info = signature_info(path)
    if not info["timestamped"] or not info["thumbprint"]:
        raise SystemExit(f"{path.name} requires a timestamped Authenticode signature.")
    return info["thumbprint"]


def write_extension_manifest(workspace):
    root = workspace / "extension"
    paths = sorted(root.rglob("*"))
    directories = [Path("extension")] + [p.relative_to(workspace) for p in paths if p.is_dir()]
    files = [p.relative_to(workspace) for p in paths if p.is_file()]

    def win(path):
        return str(path).replace("/", "\\")

    for path in directories + files:
        if any(c in str(path) for c in ('"', '$', '\r', '\n')):
            raise ValueError(f"Unsupported extension package path: {path}")

    lines = ["!macro CheckExtensionFiles"]
    lines.extend(f'  !insertmacro CheckPath "$INSTDIR\\{win(path)}"' for path in directories + files)
    lines += ["!macroend", "!macro InstallExtensionFiles"]
    for directory in directories:
        children = [path for path in files if path.parent == directory]
        if children:
            lines.append(f'  SetOutPath "$INSTDIR\\{win(directory)}"')
            lines.extend(f'  File "{win(path)}"' for path in children)
    lines += ["!macroend", "!macro RemoveExtensionFiles"]
    lines.extend(f'  Delete "$INSTDIR\\{win(path)}"' for path in files)
    lines.extend(f'  RMDir "$INSTDIR\\{win(path)}"' for path in reversed(directories))
    lines += ["!macroend", ""]
    (workspace / "extension-files.nsh").write_text("\n".join(lines), encoding="utf-8")


def package_windows(binary, output, workspace, *, personal, test_only, sign_command):
    if not test_only and not sign_command:
        raise SystemExit("Supply --sign-command for a signed release or --test-only for local unsigned packages.")
    check_checkout(personal)
    suffix = ("-personal" if personal else "") + ("-test-only" if test_only else "")
    app = workspace / "twintunnel.exe"
    shutil.copy2(binary, app)
    check_flavor(app, personal)
    for name in ("wintun.dll", "wintun-LICENSE.txt"):
        shutil.copy2(ROOT / "vendor-bin" / name, workspace / name)
    check_wintun(workspace / "wintun.dll")
    if not test_only:
        signer = sign_and_verify(app, sign_command)
        check_flavor(app, personal)
    for name in ("LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "README.txt"):
        shutil.copy2(INSTALLER / name, workspace / name)
    for browser in ("chrome", "firefox"):
        shutil.copytree(ROOT / "extension/dist" / browser, workspace / "extension" / browser)
        name = f"twintunnel-extension-{browser}-{EXTENSION_VERSION}"
        shutil.copy2(ROOT / "extension/dist" / f"{name}.zip", output / f"{name}{suffix}.zip")

    portable = f"TwinTunnel-{VERSION}-windows-x64-portable{suffix}"
    with zipfile.ZipFile(output / f"{portable}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(workspace.rglob("*")):
            if path.is_file():
                archive.write(path, (Path(portable) / path.relative_to(workspace)).as_posix())

    for name in ("twintunnel.nsi", "twintunnel.ico"):
        shutil.copy2(INSTALLER / name, workspace / name)
    write_extension_manifest(workspace)
    (workspace / "out").mkdir()
    makensis = shutil.which("makensis")
    if makensis is None:
        raise SystemExit("Install NSIS and put makensis on PATH.")
    define = "/DOUTDIR=out" if Path(makensis).suffix.lower() == ".exe" else "-DOUTDIR=out"
    subprocess.run([makensis, define, "twintunnel.nsi"], cwd=workspace, check=True)
    setup = workspace / "out" / f"TwinTunnel-{VERSION}-setup.exe"
    if not test_only and sign_and_verify(setup, sign_command) != signer:
        raise SystemExit("The installer and app must use the same signing certificate.")
    shutil.copy2(setup, output / f"TwinTunnel-{VERSION}-setup{suffix}.exe")


def package_linux(binary, output, workspace, *, personal):
    check_checkout(personal)
    check_flavor(binary, personal)
    suffix = "-personal" if personal else ""
    name = f"TwinTunnel-{VERSION}-linux-x64{suffix}"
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
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", workspace, output / f"twintunnel{suffix}_{VERSION}_amd64.deb"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("windows", "linux"))
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--personal", action="store_true", help="Require a personal binary and label every artifact.")
    signing = parser.add_mutually_exclusive_group()
    signing.add_argument("--test-only", action="store_true", help="Windows only. Produce distinctly named unsigned local test packages.")
    signing.add_argument("--sign-command", type=parse_sign_command, metavar="JSON",
                         help='Windows signing wrapper and arguments, e.g. ["sign-release.exe", "{file}"].')
    args = parser.parse_args()
    if args.platform != "windows" and (args.test_only or args.sign_command):
        parser.error("--test-only and --sign-command are for Windows packaging only")
    binary = args.binary.resolve(strict=True)
    output = args.output.resolve()
    # Do not publish even the portable archive if a later installer verification fails.
    with TemporaryDirectory(prefix="twintunnel-package-") as temp_dir:
        workspace, staged = Path(temp_dir) / "build", Path(temp_dir) / "artifacts"
        workspace.mkdir()
        staged.mkdir()
        if args.platform == "windows":
            package_windows(binary, staged, workspace, personal=args.personal,
                            test_only=args.test_only, sign_command=args.sign_command)
        else:
            package_linux(binary, staged, workspace, personal=args.personal)
        suffix = ("-personal" if args.personal else "") + ("-test-only" if args.test_only else "")
        checksums = "".join(f"{sha256(file)}  {file.name}\n" for file in sorted(staged.iterdir()))
        (staged / f"SHA256SUMS-{args.platform}{suffix}.txt").write_bytes(checksums.encode("utf-8"))
        output.mkdir(parents=True, exist_ok=True)
        for file in staged.iterdir():
            shutil.copy2(file, output)


if __name__ == "__main__":
    main()
