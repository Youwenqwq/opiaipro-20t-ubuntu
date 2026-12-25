#!/usr/bin/env python3
"""Patch primary and backup dt.img in boot_head.bin for cgroup v2 (Ubuntu 26.04+).

Replaces 'systemd.unified_cgroup_hierarchy=0' with 'systemd.unified_cgroup_hierarchy=1'
in-place (exact same 34-byte length) and recomputes all three Ascend dt.img SHA-256
checksums (no RSA signature is present on non-secure-boot OPi AI Pro 20T firmware).
"""

import hashlib
import shutil
import struct
import sys
from pathlib import Path

DT_SLOTS = (0x3800000, 0xB800000)
OLD_ARG = b"systemd.unified_cgroup_hierarchy=0"
NEW_ARG = b"systemd.unified_cgroup_hierarchy=1"
assert len(OLD_ARG) == len(NEW_ARG)


def verify_and_patch_slot(buf: bytearray, base: int) -> int:
    magic = buf[base : base + 4]
    if magic != b"\xaa\x55\xaa\x55":
        raise RuntimeError(f"Unexpected magic at 0x{base:x}: {magic.hex()}")

    len_dtimg = struct.unpack_from("<I", buf, base + 0x0478)[0]
    len_hsdt = struct.unpack_from("<I", buf, base + 0x205C)[0]

    # Verify original checksums before touching anything
    h_hsdt_orig = bytes(buf[base + 0x2018 : base + 0x2038])
    h_dtimg_orig = bytes(buf[base + 0x0040 : base + 0x0060])
    h_hdr_orig = bytes(buf[base + 0x0560 : base + 0x0580])

    if hashlib.sha256(buf[base + 0x2100 : base + 0x2100 + len_hsdt]).digest() != h_hsdt_orig:
        raise RuntimeError(f"Slot 0x{base:x}: HSDT SHA-256 mismatch before patch")
    if hashlib.sha256(buf[base + 0x2000 : base + 0x2000 + len_dtimg]).digest() != h_dtimg_orig:
        raise RuntimeError(f"Slot 0x{base:x}: dtimg SHA-256 mismatch before patch")
    if hashlib.sha256(buf[base : base + 0x0560]).digest() != h_hdr_orig:
        raise RuntimeError(f"Slot 0x{base:x}: outer header SHA-256 mismatch before patch")

    # In-place bootargs replacement inside HSDT payload
    start = base + 0x2100
    end = start + len_hsdt
    count = 0
    pos = start
    while True:
        idx = buf.find(OLD_ARG, pos, end)
        if idx == -1:
            break
        buf[idx : idx + len(NEW_ARG)] = NEW_ARG
        count += 1
        pos = idx + len(NEW_ARG)

    if count == 0:
        raise RuntimeError(f"Slot 0x{base:x}: no occurrences of {OLD_ARG!r} found")

    # Recompute all three SHA-256 hashes in dependency order
    h_hsdt = hashlib.sha256(buf[base + 0x2100 : base + 0x2100 + len_hsdt]).digest()
    buf[base + 0x2018 : base + 0x2038] = h_hsdt

    h_dtimg = hashlib.sha256(buf[base + 0x2000 : base + 0x2000 + len_dtimg]).digest()
    buf[base + 0x0040 : base + 0x0060] = h_dtimg

    h_hdr = hashlib.sha256(buf[base : base + 0x0560]).digest()
    buf[base + 0x0560 : base + 0x0580] = h_hdr

    # Re-verify
    assert hashlib.sha256(buf[base + 0x2100 : base + 0x2100 + len_hsdt]).digest() == bytes(
        buf[base + 0x2018 : base + 0x2038]
    )
    assert hashlib.sha256(buf[base + 0x2000 : base + 0x2000 + len_dtimg]).digest() == bytes(
        buf[base + 0x0040 : base + 0x0060]
    )
    assert hashlib.sha256(buf[base : base + 0x0560]).digest() == bytes(
        buf[base + 0x0560 : base + 0x0580]
    )
    return count


def main() -> None:
    if len(sys.argv) != 3:
        print(f"Usage: {sys.argv[0]} <input_boot_head.bin> <output_boot_head.bin>", file=sys.stderr)
        sys.exit(1)

    src = Path(sys.argv[1])
    dst = Path(sys.argv[2])
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)

    data = bytearray(dst.read_bytes())
    for slot in DT_SLOTS:
        n = verify_and_patch_slot(data, slot)
        print(f"Patched dt.img slot 0x{slot:08x}: replaced {n} bootargs entries and updated 3 SHA-256 hashes")

    dst.write_bytes(data)
    print(f"Wrote cgroup v2 patched boot head to {dst}")


if __name__ == "__main__":
    main()
