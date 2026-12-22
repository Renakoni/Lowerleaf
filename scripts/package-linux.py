"""Build a portable Linux preview with the editor and its Typst worker."""
import hashlib
import os
from pathlib import Path
import shutil
import tarfile
import tempfile

from package_workspace import build_release, notices


TARGET = "x86_64-unknown-linux-gnu"


def portable(member):
    member.uid = member.gid = 0
    member.uname = member.gname = ""
    member.mode = 0o755 if member.isdir() or member.mode & 0o111 else 0o644
    return member


def main():
    os.chdir(Path(__file__).resolve().parents[1])
    version, binaries, packages = build_release(TARGET)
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
        for path in ["assets/LICENSE-typst.txt", "assets/NOTICE-typst.txt"]:
            shutil.copy(path, engine)
        notices(packages, bundle)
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
