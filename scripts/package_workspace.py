"""Cargo artifacts and license files shared by the macOS and Linux packages."""
import json
from pathlib import Path
import re
import shutil
import subprocess


def build_release(target):
    if subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip() != target:
        raise SystemExit(f"Build on {target}")
    # Use this build's artifacts, including fresh ones from Cargo's cache.
    log = subprocess.check_output([
        "cargo", "build", "--workspace", "--release", "--locked",
        "--message-format=json-render-diagnostics",
    ])
    built = set()
    binaries = {}
    for line in log.splitlines():
        msg = json.loads(line)
        if msg["reason"] == "compiler-artifact":
            built.add(msg["package_id"])
            if msg["executable"]:
                binaries[msg["target"]["name"]] = Path(msg["executable"])
    meta = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--offline", "--format-version", "1",
        "--filter-platform", target,
    ]))
    packages = {p["id"]: p for p in meta["packages"]}
    version = next(p["version"] for p in packages.values() if p["name"] == "lowerleaf")
    return version, binaries, [packages[key] for key in built]


# Embedded assets and borrowed code with separate terms, as in notices.ps1.
EXTRA = {
    "epaint_default_fonts": "fonts/*.txt",
    "hayro-cmap": "assets/LICENSE.txt",
    "hayro-interpret": "assets/LICENSE_FOXIT",
    "hayro-jpeg2000": "assets/LICENSE.txt",
    "krilla": "icc/LICENSE",
    "regex-syntax": "src/unicode_tables/LICENSE-UNICODE",
    "rustybuzz": "scripts/ms-use/COPYING",
    "tracing-core": "src/spin/LICENSE",
    "ureq": "src/chunked/LICENSE-*",
}


def notices(packages, bundle):
    pattern = re.compile(
        r"^(COPYING|LICEN[CS]E|NOTICE|AUTHORS|COPYRIGHT|UNLICENSE|THIRD[_-]PARTY|PATENTS|FTL|OFL)",
        re.I,
    )
    bodies = {}
    with (bundle / "THIRD-PARTY.txt").open("w", encoding="utf-8") as out:
        print("Lowerleaf | Rust dependencies and licenses\n", file=out)
        for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
            name, version = pkg["name"], pkg["version"]
            source = pkg["source"]
            if not source:
                continue
            url = source[4:] if source.startswith("git+") else f"https://crates.io/crates/{name}/{version}"
            print(f"{name} {version}  {pkg['license']}  {url}", file=out)
            root = Path(pkg["manifest_path"]).parent
            files = [f for f in root.iterdir() if f.is_file() and pattern.match(f.name)]
            if name in EXTRA:
                files.extend(root.glob(EXTRA[name]))
            for path in sorted(files):
                text = path.read_text(encoding="utf-8-sig").strip()
                bodies.setdefault(text, []).append(f"{name} {version} / {path.relative_to(root)}")
        for text, labels in bodies.items():
            print("", "-" * 60, *labels, "", text, sep="\n", file=out)
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    shutil.copyfile(sysroot / "share/doc/rust/COPYRIGHT-library.html", bundle / "COPYRIGHT-rust.html")
    for path in ["LICENSE", "assets/fontdone/Attribution.txt"]:
        shutil.copy(path, bundle)
