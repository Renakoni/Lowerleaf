"""Build an ad-hoc signed Apple silicon app and optional preview downloads."""
import argparse
import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

from package_workspace import build_release, notices


def run(*args):
    subprocess.run(args, check=True)


def bundle_info(version, preview):
    return {
        "CFBundlePackageType": "APPL",
        "CFBundleName": "Lowerleaf",
        "CFBundleDisplayName": "Lowerleaf",
        "CFBundleIdentifier": "io.github.renakoni.lowerleaf",
        "CFBundleExecutable": "lowerleaf",
        "CFBundleIconFile": "Lowerleaf.icns",
        "CFBundleVersion": f"{version}b{preview}" if preview else version,
        "CFBundleShortVersionString": version,
        "CFBundleDevelopmentRegion": "en",
        "CFBundleLocalizations": ["zh-Hans", "en"],
        "LSApplicationCategoryType": "public.app-category.productivity",
        "LSMinimumSystemVersion": "11.0",
        "NSHighResolutionCapable": True,
        "NSSupportsAutomaticTermination": False,
        "NSSupportsSuddenTermination": False,
        "NSDesktopFolderUsageDescription":
            "Lowerleaf reads the chapters, images and references in your project on the Desktop and saves your edits.",
        "NSDocumentsFolderUsageDescription":
            "Lowerleaf reads the chapters, images and references in your project in Documents and saves your edits.",
        "NSDownloadsFolderUsageDescription":
            "Lowerleaf reads the chapters, images and references in your project in Downloads and saves your edits.",
        "CFBundleDocumentTypes": [
            {
                "CFBundleTypeName": name,
                "CFBundleTypeRole": "Editor",
                "LSHandlerRank": "Alternate",
                "CFBundleTypeExtensions": extensions,
            }
            for name, extensions in [("LaTeX", ["tex", "ltx"]), ("Typst", ["typ"])]
        ],
    }


def make_app(app, info, binaries, packages):
    contents = app / "Contents"
    tools = contents / "MacOS"
    resources = contents / "Resources"
    localized = resources / "zh-Hans.lproj" / "InfoPlist.strings"
    tools.mkdir(parents=True)
    localized.parent.mkdir(parents=True)
    for name in ["lowerleaf", "lowerleaf-typst"]:
        dest = tools / name
        shutil.copyfile(binaries[name], dest).chmod(0o755)
        run("lipo", "-verify_arch", "arm64", dest)

    notices(packages, resources)
    for pattern in ["THIRD_PARTY.md", "MACOS.md", "assets/LICENSE-*.txt", "assets/NOTICE-*.txt"]:
        for path in Path(".").glob(pattern):
            shutil.copyfile(path, resources / path.name)
    iconset = app.parent / "Lowerleaf.iconset"
    run("swift", "scripts/macos-icon.swift", iconset)
    run("iconutil", "--convert", "icns", iconset, "--output", resources / "Lowerleaf.icns")
    plist = contents / "Info.plist"
    plist.write_bytes(plistlib.dumps(info))
    shutil.copyfile("scripts/macos-InfoPlist.strings", localized)
    run("plutil", "-lint", plist, localized)
    for item in [tools / "lowerleaf-typst", app]:
        run("codesign", "--force", "--sign", "-", "--timestamp=none", item)


def verify_app(app):
    run("codesign", "--verify", "--deep", "--strict", "--verbose=2", app)


def verify_dmg(dmg):
    # Finder metadata can invalidate a bundle after signing. Check the
    # distributed copy and eject only the device returned by this attach.
    run("hdiutil", "verify", "-quiet", dmg)
    mounted = subprocess.check_output([
        "diskutil", "image", "attach", "--readOnly", "--nobrowse", "--plist", dmg,
    ])
    devices = plistlib.loads(mounted)["system-entities"]
    try:
        volume = next(Path(d["mount-point"]) for d in devices if d.get("mount-point"))
        if os.readlink(volume / "Applications") != "/Applications":
            raise SystemExit("Unexpected Applications shortcut")
        verify_app(volume / "Lowerleaf.app")
    finally:
        run("diskutil", "eject", devices[0]["dev-entry"])


def downloads(app, version, preview):
    import dmgbuild

    stage = app.parent
    name = f"Lowerleaf-{version}-macos-arm64-preview.{preview}"
    dmg = stage / f"{name}.dmg"
    archive = stage / f"{name}.zip"
    run("swift", "scripts/macos-dmg.swift", stage, f"{version} Preview {preview}")
    dmgbuild.build_dmg(str(dmg), "Lowerleaf", settings={
        "files": [str(app)],
        "symlinks": {"Applications": "/Applications"},
        "icon": str(app / "Contents/Resources/Lowerleaf.icns"),
        "background": str(stage / "background.png"),
        # Finder includes the title bar in the window height.
        "window_rect": ((300, 210), (640, 392)),
        "icon_locations": {app.name: (158, 170), "Applications": (482, 170)},
        "icon_size": 112,
        "text_size": 14,
    })
    verify_dmg(dmg)
    run("ditto", "-c", "-k", "--norsrc", "--noextattr", "--keepParent", app, archive)
    run("ditto", "-x", "-k", archive, stage / "unpacked")
    verify_app(stage / "unpacked" / app.name)
    checksums = stage / "SHA256SUMS.txt"
    with checksums.open("w", encoding="ascii") as out:
        for path in [dmg, archive]:
            with path.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            print(f"{digest}  {path.name}", file=out)
    return [dmg, archive, checksums]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, nargs="?", default=Path("dist/macos"))
    parser.add_argument("--preview", type=int, metavar="N", help="also build DMG, ZIP and SHA256SUMS.txt")
    args = parser.parse_args()
    if args.preview is not None and not 1 <= args.preview <= 255:
        parser.error("preview number must be between 1 and 255")
    os.chdir(Path(__file__).resolve().parents[1])
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if os.path.lexists(output / "Lowerleaf.app") or args.preview and any(output.iterdir()):
        parser.error("choose a fresh output directory to avoid replacing an existing build")

    # Remove local source paths from diagnostics embedded in the executables.
    os.environ.setdefault("CARGO_BUILD_JOBS", "4")
    if args.preview:
        os.environ["LOWERLEAF_MACOS_PREVIEW"] = str(args.preview)
    else:
        os.environ.pop("LOWERLEAF_MACOS_PREVIEW", None)
    flags = os.environ.get("CARGO_ENCODED_RUSTFLAGS")
    flags = flags.split("\x1f") if flags else os.environ.get("RUSTFLAGS", "").split()
    flags.extend([f"--remap-path-prefix={Path.home()}=/build/home",
                  f"--remap-path-prefix={Path.cwd()}=/build/lowerleaf"])
    os.environ["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    version, binaries, packages = build_release("aarch64-apple-darwin")
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        app = Path(tmp) / "Lowerleaf.app"
        make_app(app, bundle_info(version, args.preview), binaries, packages)
        artifacts = [app]
        if args.preview:
            artifacts.extend(downloads(app, version, args.preview))
        else:
            verify_app(app)
        for item in artifacts:
            print(item.rename(output / item.name))


if __name__ == "__main__":
    main()
