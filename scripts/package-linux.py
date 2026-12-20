"""Build a portable Linux preview with the editor and its Typst worker."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile


TARGET = "x86_64-unknown-linux-gnu"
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


def portable(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
    return member


def main():
    os.chdir(Path(__file__).resolve().parents[1])
    if subprocess.check_output(["rustc", "--print", "host-tuple"], text=True).strip() != TARGET:
        raise SystemExit(f"Build on {TARGET}")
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
        "--filter-platform", TARGET,
    ]))
    packages = {p["id"]: p for p in meta["packages"]}
    version = next(p["version"] for p in packages.values() if p["name"] == "lowerleaf")
    name = f"Lowerleaf-{version}-linux-x86_64-preview"
    dist = Path("dist")
    dist.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dist) as tmp:
        bundle = Path(tmp) / name
        engine = bundle / "engine"
        (engine / "bin").mkdir(parents=True)
        for binary, folder in [("lowerleaf", bundle), ("lowerleaf-typst", engine / "bin")]:
            path = binaries[binary]
            with path.open("rb") as f:
                header = f.read(20)
            if header[:6] != b"\x7fELF\x02\x01" or header[18:20] != b"\x3e\x00":
                raise SystemExit(f"Expected x86_64 ELF in {path}")
            shutil.copyfile(path, folder / binary).chmod(0o755)
        shutil.copyfile("LINUX.md", bundle / "README.md")
        shutil.copyfile("THIRD_PARTY.md", bundle / "CREDITS.md")
        for path in ["LICENSE", "assets/fontdone/Attribution.txt"]:
            shutil.copy(path, bundle)
        for path in ["assets/LICENSE-typst.txt", "assets/NOTICE-typst.txt"]:
            shutil.copy(path, engine)
        notices((packages[key] for key in built), bundle)
        sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
        shutil.copyfile(sysroot / "share/doc/rust/COPYRIGHT-library.html", bundle / "COPYRIGHT-rust.html")
        archive = Path(tmp) / f"{name}.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(bundle, arcname=name, filter=portable)
        with archive.open("rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
        path = archive.replace(dist / archive.name)
        path.with_suffix(".gz.sha256").write_text(f"{digest}  {path.name}\n", encoding="ascii")
        print(path)


if __name__ == "__main__":
    main()
