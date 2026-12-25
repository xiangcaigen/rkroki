#!/usr/bin/env python3
"""Check a Windows PE binary for dynamic CRT imports, manifest and version info.

Usage: python3 scripts/check_pe_imports.py <exe> [--report-only]
"""

import argparse
import struct
import sys


class PEError(Exception):
    pass


FORBIDDEN_EXACT = {
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "msvcp140.dll",
    "ucrtbase.dll",
}


def is_forbidden(name: str) -> bool:
    lower = name.lower()
    if lower in FORBIDDEN_EXACT:
        return True
    if not lower.endswith(".dll"):
        return False
    return (
        lower.startswith("msvcp140_")
        or lower.startswith("msvcr")
        or lower.startswith("api-ms-win-crt-")
    )


class PE:
    def __init__(self, data: bytes):
        self.data = data
        size = len(data)
        if size < 64 or data[:2] != b"MZ":
            raise PEError("not a PE file (missing MZ DOS signature)")
        (pe_offset,) = struct.unpack_from("<I", data, 0x3C)
        if pe_offset + 24 > size or data[pe_offset : pe_offset + 4] != b"PE\0\0":
            raise PEError("not a PE file (missing PE signature)")
        coff = pe_offset + 4
        (
            _machine,
            num_sections,
            _timestamp,
            _sym_ptr,
            _num_syms,
            opt_size,
            _characteristics,
        ) = struct.unpack_from("<HHIIIHH", data, coff)
        opt = coff + 20
        if opt + opt_size > size or opt_size < 2:
            raise PEError("truncated optional header")
        (magic,) = struct.unpack_from("<H", data, opt)
        if magic == 0x10B:
            dir_count_off = opt + 92
            dirs_off = opt + 96
        elif magic == 0x20B:
            dir_count_off = opt + 108
            dirs_off = opt + 112
        else:
            raise PEError(f"unknown optional header magic 0x{magic:04x}")
        if dir_count_off + 4 > size:
            raise PEError("truncated optional header")
        (num_dirs,) = struct.unpack_from("<I", data, dir_count_off)
        self.dirs = []
        for i in range(min(num_dirs, 16)):
            pos = dirs_off + i * 8
            if pos + 8 > size:
                raise PEError("truncated data directory")
            self.dirs.append(struct.unpack_from("<II", data, pos))

        sec_off = opt + opt_size
        self.sections = []
        for i in range(num_sections):
            pos = sec_off + i * 40
            if pos + 40 > size:
                raise PEError("truncated section table")
            (
                _name,
                virtual_size,
                virtual_address,
                raw_size,
                raw_ptr,
                *_rest,
            ) = struct.unpack_from("<8sIIIIIIHHI", data, pos)
            self.sections.append((virtual_address, max(virtual_size, raw_size), raw_ptr))
        self.size_of_headers = sec_off + num_sections * 40

    def rva_to_offset(self, rva: int) -> int:
        for va, span, raw_ptr in self.sections:
            if va <= rva < va + span:
                offset = raw_ptr + (rva - va)
                if offset >= len(self.data):
                    raise PEError(f"RVA 0x{rva:x} maps outside the file")
                return offset
        if rva < self.size_of_headers:
            return rva
        raise PEError(f"RVA 0x{rva:x} is not mapped by any section")

    def read_cstr(self, offset: int) -> str:
        if offset >= len(self.data):
            raise PEError(f"string offset {offset} is outside the file")
        end = self.data.find(b"\0", offset, min(len(self.data), offset + 512))
        if end < 0:
            raise PEError(f"unterminated string at offset {offset}")
        return self.data[offset:end].decode("latin-1")

    def directory(self, index: int) -> tuple[int, int]:
        if index >= len(self.dirs):
            return (0, 0)
        return self.dirs[index]

    def imports(self) -> list[str]:
        names: list[str] = []
        va, _size = self.directory(1)
        if va:
            offset = self.rva_to_offset(va)
            while True:
                if offset + 20 > len(self.data):
                    raise PEError("truncated import descriptor table")
                desc = self.data[offset : offset + 20]
                if desc == b"\0" * 20:
                    break
                (name_rva,) = struct.unpack_from("<I", desc, 12)
                if name_rva:
                    names.append(self.read_cstr(self.rva_to_offset(name_rva)))
                offset += 20
        va, _size = self.directory(13)
        if va:
            offset = self.rva_to_offset(va)
            while True:
                if offset + 32 > len(self.data):
                    raise PEError("truncated delay import descriptor table")
                desc = self.data[offset : offset + 32]
                if desc == b"\0" * 32:
                    break
                (name_rva,) = struct.unpack_from("<I", desc, 4)
                if name_rva:
                    names.append(self.read_cstr(self.rva_to_offset(name_rva)))
                offset += 32
        return names


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", help="path to the PE executable")
    parser.add_argument(
        "--report-only",
        action="store_true",
        help="print the conclusion without failing the process",
    )
    args = parser.parse_args()

    try:
        with open(args.exe, "rb") as f:
            data = f.read()
        pe = PE(data)
        dlls = pe.imports()
    except (OSError, PEError, struct.error) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    print("Imported DLLs:")
    for name in dlls:
        print(f"  {name}")
    if not dlls:
        print("  (none)")

    bad = sorted({name for name in dlls if is_forbidden(name)})
    has_manifest = b"requestedExecutionLevel" in data
    has_version = "FileVersion".encode("utf-16-le") in data

    failures = []
    if bad:
        failures.append(
            "dynamic CRT dependencies: "
            + ", ".join(bad)
            + "; link the CRT statically (-C target-feature=+crt-static)"
        )
    if not has_manifest:
        failures.append("missing manifest marker requestedExecutionLevel")
    if not has_version:
        failures.append("missing version resource marker FileVersion (UTF-16LE)")

    print(f"Manifest requestedExecutionLevel: {'OK' if has_manifest else 'MISSING'}")
    print(f"Version resource FileVersion: {'OK' if has_version else 'MISSING'}")
    if failures:
        for message in failures:
            print(f"FAIL: {message}")
        print("REPORT: verification failed" if args.report_only else "RESULT: FAIL")
        return 0 if args.report_only else 1
    print("REPORT: verification passed" if args.report_only else "RESULT: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
