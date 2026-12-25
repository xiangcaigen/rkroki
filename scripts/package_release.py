#!/usr/bin/env python3
"""Package a built rkroki binary into a platform release archive."""

import argparse
import io
import re
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

PLATFORMS = {
    "linux-x86_64": ("rkroki", ".tar.gz"),
    "windows-x86_64": ("rkroki.exe", ".zip"),
    "windows-arm64": ("rkroki.exe", ".zip"),
    "macos-universal": ("rkroki", ".tar.gz"),
}

TOP_FILES = ("LICENSE", "README.md", "THIRD_PARTY_NOTICES.md")
FIXED_MTIME = 0
ZIP_DATE_TIME = (1980, 1, 1, 0, 0, 0)


def cargo_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    package = text.split("[package]", 1)[1].split("\n[", 1)[0]
    match = re.search(r'^version\s*=\s*"([^"]+)"', package, re.MULTILINE)
    if not match:
        raise ValueError("Cargo.toml [package] has no version field")
    return match.group(1)


def check_tag(tag: str) -> None:
    if not re.fullmatch(r"v[0-9A-Za-z.+-]+", tag):
        raise ValueError(f"invalid tag {tag!r}: expected v<version>")
    version = cargo_version()
    if tag != "v" + version:
        raise ValueError(f"tag {tag!r} does not match Cargo.toml version {version!r} (expected v{version})")


def collect_docs() -> list[tuple[str, Path]]:
    entries: list[tuple[str, Path]] = []
    for name in TOP_FILES:
        path = ROOT / name
        if not path.is_file():
            raise FileNotFoundError(f"missing required file: {path}")
        entries.append((name, path))
    licenses = ROOT / "licenses"
    if not licenses.is_dir():
        raise FileNotFoundError(f"missing required directory: {licenses}")
    for path in sorted(licenses.rglob("*")):
        if path.is_file():
            entries.append((path.relative_to(ROOT).as_posix(), path))
    return entries


def write_tar(archive: Path, base: str, binary: Path, binary_name: str, docs: list[tuple[str, Path]]) -> None:
    with tarfile.open(archive, "w:gz", format=tarfile.USTAR_FORMAT) as tf:
        dir_info = tarfile.TarInfo(base + "/")
        dir_info.type = tarfile.DIRTYPE
        dir_info.mode = 0o755
        dir_info.mtime = FIXED_MTIME
        dir_info.uid = 0
        dir_info.gid = 0
        dir_info.uname = ""
        dir_info.gname = ""
        tf.addfile(dir_info)

        items = [(binary_name, binary, 0o755)] + [(rel, path, 0o644) for rel, path in docs]
        for rel, path, mode in items:
            data = path.read_bytes()
            info = tarfile.TarInfo(f"{base}/{rel}")
            info.size = len(data)
            info.mode = mode
            info.mtime = FIXED_MTIME
            info.uid = 0
            info.gid = 0
            info.uname = ""
            info.gname = ""
            tf.addfile(info, io.BytesIO(data))


def write_zip(archive: Path, base: str, binary: Path, binary_name: str, docs: list[tuple[str, Path]]) -> None:
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        dir_info = zipfile.ZipInfo(base + "/", date_time=ZIP_DATE_TIME)
        dir_info.compress_type = zipfile.ZIP_STORED
        dir_info.external_attr = 0o40755 << 16
        zf.writestr(dir_info, b"")

        items = [(binary_name, binary, 0o644)] + [(rel, path, 0o644) for rel, path in docs]
        for rel, path, mode in items:
            info = zipfile.ZipInfo(f"{base}/{rel}", date_time=ZIP_DATE_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3
            info.external_attr = mode << 16
            zf.writestr(info, path.read_bytes())


def main() -> int:
    parser = argparse.ArgumentParser(description="Package rkroki binary for a GitHub Release")
    parser.add_argument("--binary", required=True, type=Path, help="path to the built rkroki binary")
    parser.add_argument("--tag", required=True, help="release tag, e.g. v0.4.5")
    parser.add_argument("--platform", required=True, choices=sorted(PLATFORMS), help="target platform")
    parser.add_argument("--out", required=True, type=Path, help="output directory")
    args = parser.parse_args()

    try:
        check_tag(args.tag)
    except (OSError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    binary = args.binary
    if not binary.is_file():
        print(f"error: binary not found: {binary}", file=sys.stderr)
        return 1

    try:
        docs = collect_docs()
    except OSError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    binary_name, suffix = PLATFORMS[args.platform]
    base = f"rkroki-{args.tag}-{args.platform}"
    args.out.mkdir(parents=True, exist_ok=True)
    archive = args.out / (base + suffix)
    try:
        if suffix == ".zip":
            write_zip(archive, base, binary, binary_name, docs)
        else:
            write_tar(archive, base, binary, binary_name, docs)
    except OSError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(f"created {archive} ({archive.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
