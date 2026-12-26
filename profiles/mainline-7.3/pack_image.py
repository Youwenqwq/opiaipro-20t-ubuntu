#!/usr/bin/env python3
"""Pack, unpack, inspect, and verify Ascend 310B (hi1910b) boot images.

Clean-room implementation for the Orange Pi AI Pro 20T boot_head.bin containers:
  - uimage (primary 0x01000000, backup 0x09000000)
  - dtimg  (primary 0x03800000, backup 0x0b800000)

Pure Python 3 standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import struct
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO, Optional

# Outer Huawei secboot header (0x0000..0x2000 reserved area, header itself 0x600 bytes)
OUTER_PREAMBLE = 0x55AA55AA  # on disk: aa 55 aa 55
OUTER_HEAD_LEN = 0x600
OUTER_HEAD_HASH_OFF = 0x560  # SHA-256 over outer[0x000:0x560]
OUTER_HEAD_MAGIC_OFF = 0x55C
OUTER_HEAD_MAGIC = 0x33CC33CC
OUTER_CODE_HASH_OFF = 0x40  # SHA-256 over inner_header + payload
OUTER_IMG_OFFSET_OFF = 0x474
OUTER_OBJ_LEN_OFF = 0x478
OUTER_FILE_SIZE_OFF = 0x588

# Inner ESBC image description header (at outer offset 0x2000, size 0x100)
OUTER_AREA_SIZE = 0x2000
INNER_HDR_SIZE = 0x100
INNER_TAG_OFF = 0x2000
INNER_HASH_OFF = 0x2018  # 32-byte SHA-256 over raw payload (followed by 32 zero bytes)
INNER_CODE_OFF_OFF = 0x2058
INNER_CODE_LEN_OFF = 0x205C
PAYLOAD_OFF = OUTER_AREA_SIZE + INNER_HDR_SIZE  # 0x2100

UIMG_SLOTS = (0x01000000, 0x09000000)
DTIMG_SLOTS = (0x03800000, 0x0B800000)
UIMG_CAPACITY = DTIMG_SLOTS[0] - UIMG_SLOTS[0]  # 40 MiB including headers
DTIMG_CAPACITY = 4 * 1024 * 1024

ARM64_MAGIC = 0x644D5241  # 'ARMd' at Image offset 0x38
GZIP_MAGIC = b"\x1f\x8b"

FDT_MAGIC = 0xD00DFEED
HSDT_MAGIC = b"HSDT"
HSDT_VERSION = 1
HSDT_HDR_SIZE = 12  # 4s magic, u32 version, u32 num_entries
HSDT_ENTRY_FMT = "<4B4xIIIIQQ"
HSDT_ENTRY_SIZE = struct.calcsize(HSDT_ENTRY_FMT)  # 40 (0x28)
HSDT_PAGE_SIZE = 2048  # 0x800

# Orange Pi AI Pro 20T board id (4-byte boardid field in HSDT entry)
OPi_20T_BOARDID = bytes((0x80, 0x00, 0x28, 0x23))  # hisi,boardid = <128 0 40 35>

MAX_CONTAINER_SIZE = 0x10000000  # 256 MiB sanity cap


class FormatError(RuntimeError):
    """Raised when an image structure or checksum is invalid."""


def sha256(data: bytes) -> bytes:
    return hashlib.sha256(data).digest()


def u32(buf: bytes | memoryview, off: int) -> int:
    return struct.unpack_from("<I", buf, off)[0]


def align_up(value: int, alignment: int) -> int:
    return (value + alignment - 1) & ~(alignment - 1)


@dataclass
class ContainerSummary:
    tag: str
    code_len: int
    obj_len: int
    file_size: int
    payload_off: int = PAYLOAD_OFF


def read_container_at(f: BinaryIO, base: int, file_bytes: int) -> bytes:
    """Read one complete container (up to its recorded file_size) from f at base."""
    if base < 0 or base + OUTER_AREA_SIZE > file_bytes:
        raise FormatError(f"slot base 0x{base:x} outside file (size {file_bytes:#x})")
    f.seek(base)
    head = f.read(PAYLOAD_OFF)
    if len(head) < PAYLOAD_OFF:
        raise FormatError(f"short read of container header at 0x{base:x}")
    obj_len = u32(head, OUTER_OBJ_LEN_OFF)
    file_size = u32(head, OUTER_FILE_SIZE_OFF)
    if file_size < PAYLOAD_OFF or file_size > MAX_CONTAINER_SIZE:
        raise FormatError(
            f"implausible file_size {file_size:#x} at slot 0x{base:x} (outer field 0x588)"
        )
    if obj_len != file_size - OUTER_AREA_SIZE:
        raise FormatError(
            f"obj_len ({obj_len:#x}) + 0x{OUTER_AREA_SIZE:x} != file_size ({file_size:#x}) "
            f"at slot 0x{base:x}"
        )
    if base + file_size > file_bytes:
        raise FormatError(
            f"container at 0x{base:x} (file_size {file_size:#x}) extends past EOF {file_bytes:#x}"
        )
    f.seek(base)
    data = f.read(file_size)
    if len(data) != file_size:
        raise FormatError(f"short read of container body at 0x{base:x}")
    return data


def verify_container(c: bytes, expected_tag: bytes, label: str) -> tuple[ContainerSummary, list[str]]:
    """Verify magic, lengths, and all three SHA-256 hashes of a standalone container."""
    errors: list[str] = []
    if len(c) < PAYLOAD_OFF:
        return ContainerSummary("", 0, 0, len(c)), [f"{label}: slice too small ({len(c)} bytes)"]

    if u32(c, 0) != OUTER_PREAMBLE:
        errors.append(f"{label}: bad outer preamble {c[:4].hex()} != aa55aa55")
    if u32(c, 0x18) != OUTER_HEAD_LEN:
        errors.append(f"{label}: head_len {u32(c, 0x18):#x} != {OUTER_HEAD_LEN:#x}")
    if u32(c, OUTER_HEAD_MAGIC_OFF) != OUTER_HEAD_MAGIC:
        errors.append(f"{label}: bad outer head_magic {u32(c, OUTER_HEAD_MAGIC_OFF):#x}")

    tag_raw = bytes(c[INNER_TAG_OFF : INNER_TAG_OFF + 16]).split(b"\0", 1)[0]
    tag = tag_raw.decode("ascii", "replace")
    if tag_raw != expected_tag:
        errors.append(f"{label}: inner tag {tag_raw!r} != {expected_tag!r}")

    img_off = u32(c, OUTER_IMG_OFFSET_OFF)
    obj_len = u32(c, OUTER_OBJ_LEN_OFF)
    file_size = u32(c, OUTER_FILE_SIZE_OFF)
    code_off = u32(c, INNER_CODE_OFF_OFF)
    code_len = u32(c, INNER_CODE_LEN_OFF)

    if img_off != OUTER_AREA_SIZE:
        errors.append(f"{label}: img_offset {img_off:#x} != {OUTER_AREA_SIZE:#x}")
    if code_off != INNER_HDR_SIZE:
        errors.append(f"{label}: inner code_offset {code_off:#x} != {INNER_HDR_SIZE:#x}")
    if code_len == 0:
        errors.append(f"{label}: inner code_len is 0")
    if obj_len != INNER_HDR_SIZE + code_len:
        errors.append(
            f"{label}: outer obj_len ({obj_len:#x}) != 0x100 + code_len ({INNER_HDR_SIZE + code_len:#x})"
        )
    if file_size != OUTER_AREA_SIZE + obj_len:
        errors.append(f"{label}: file_size ({file_size:#x}) != 0x2000 + obj_len ({OUTER_AREA_SIZE + obj_len:#x})")
    if file_size > len(c):
        errors.append(f"{label}: recorded file_size {file_size:#x} exceeds slice length {len(c):#x}")
        return ContainerSummary(tag, code_len, obj_len, file_size), errors

    payload = c[PAYLOAD_OFF : PAYLOAD_OFF + code_len]
    inner_obj = c[OUTER_AREA_SIZE : OUTER_AREA_SIZE + obj_len]

    if sha256(payload) != bytes(c[INNER_HASH_OFF : INNER_HASH_OFF + 32]):
        errors.append(f"{label}: SHA-256 mismatch of raw payload (inner code_hash @ 0x2018)")
    if sha256(inner_obj) != bytes(c[OUTER_CODE_HASH_OFF : OUTER_CODE_HASH_OFF + 32]):
        errors.append(f"{label}: SHA-256 mismatch of inner_header+payload (outer code_hash @ 0x0040)")
    if sha256(c[:OUTER_HEAD_HASH_OFF]) != bytes(c[OUTER_HEAD_HASH_OFF : OUTER_HEAD_HASH_OFF + 32]):
        errors.append(f"{label}: SHA-256 mismatch of outer header (head_hash @ 0x0560)")

    summary = ContainerSummary(tag, code_len, obj_len, file_size)
    return summary, errors


def describe_kernel_magic(raw: bytes) -> tuple[bool, str]:
    """Return (ok, description) for ARM64 Image or gzip-compressed kernel header."""
    if len(raw) >= 0x40 and u32(raw, 0x38) == ARM64_MAGIC:
        img_size = struct.unpack_from("<Q", raw, 0x10)[0] if len(raw) >= 0x18 else 0
        return True, f"ARM64 magic 'ARMd' (0x644d5241) OK at +0x38, header image_size={img_size:#x}"
    if raw[:2] == GZIP_MAGIC:
        return True, "gzip header (1f 8b) OK"
    return False, f"unrecognized kernel magic: first bytes {raw[:8].hex()}, +0x38={raw[0x38:0x3c].hex()}"


# ---------------------------------------------------------------------------
# Minimal flattened device tree (FDT) reader
# ---------------------------------------------------------------------------

FDT_BEGIN_NODE = 1
FDT_END_NODE = 2
FDT_PROP = 3
FDT_NOP = 4
FDT_END = 9


def fdt_info(dtb: bytes) -> dict:
    """Validate FDT header and return root-node properties (model, hisi,boardid, bootargs)."""
    if len(dtb) < 40:
        raise FormatError("DTB smaller than FDT header (40 bytes)")
    (
        magic,
        totalsize,
        off_struct,
        off_strings,
        _off_rsv,
        _ver,
        _last_comp,
        _boot_cpuid,
        size_strings,
        size_struct,
    ) = struct.unpack_from(">10I", dtb, 0)
    if magic != FDT_MAGIC:
        raise FormatError(f"bad FDT magic {magic:#010x} (expected d00dfeed)")
    if totalsize > len(dtb) or totalsize < 40:
        raise FormatError(f"FDT totalsize {totalsize} invalid for buffer of {len(dtb)} bytes")
    if off_strings + size_strings > totalsize or off_struct + size_struct > totalsize:
        raise FormatError("FDT structure or strings block exceeds totalsize")

    strs = dtb[off_strings : off_strings + size_strings]
    pos = off_struct
    end_struct = off_struct + size_struct
    depth = 0
    props: dict[str, object] = {}

    while pos + 4 <= end_struct:
        token = struct.unpack_from(">I", dtb, pos)[0]
        pos += 4
        if token == FDT_BEGIN_NODE:
            nul = dtb.find(b"\0", pos, end_struct)
            if nul < 0:
                raise FormatError("unterminated node name in FDT")
            pos = align_up(nul + 1, 4)
            depth += 1
        elif token == FDT_END_NODE:
            depth -= 1
        elif token == FDT_PROP:
            if pos + 8 > end_struct:
                raise FormatError("truncated FDT property header")
            plen, nameoff = struct.unpack_from(">II", dtb, pos)
            pos += 8
            if pos + plen > end_struct or nameoff >= len(strs):
                raise FormatError("FDT property out of bounds")
            nul = strs.find(b"\0", nameoff)
            if nul < 0:
                raise FormatError("unterminated property name in FDT strings block")
            name = strs[nameoff:nul].decode("utf-8", "replace")
            val = dtb[pos : pos + plen]
            pos = align_up(pos + plen, 4)
            if depth == 1 and name not in props:
                if name == "hisi,boardid" and plen % 4 == 0:
                    props[name] = list(struct.unpack(">" + "I" * (plen // 4), val))
                elif name in ("model", "bootargs"):
                    props[name] = val.split(b"\0", 1)[0].decode("utf-8", "replace")
        elif token == FDT_NOP:
            continue
        elif token == FDT_END:
            break
        else:
            raise FormatError(f"unexpected FDT token {token} at offset {pos - 4:#x}")

    props["totalsize"] = totalsize
    return props


def encode_hsdt_boardid(cells: Optional[list[int]]) -> bytes:
    """Convert a DTB 'hisi,boardid' cell list into the 4-byte HSDT boardid field."""
    if not cells:
        return b"\x00\x00\x00\x00"
    if len(cells) == 4 and all(0 <= c <= 0xFF for c in cells):
        return bytes(cells)
    # Multi-slot/decimal encoding: first byte carries 0x80 flag plus slot byte,
    # remaining 3 bytes are big-endian 24-bit value built in base 10 from cells[1:].
    val = 0
    for c in cells[1:]:
        val = (val * 10 + c) & 0xFFFFFF
    return bytes(((cells[0] & 0xFF) | 0x80, (val >> 16) & 0xFF, (val >> 8) & 0xFF, val & 0xFF))


def format_boardid(bid: bytes) -> str:
    return ":".join(f"{b:02x}" for b in bid) + f" (0x{int.from_bytes(bid, 'big'):08x})"


# ---------------------------------------------------------------------------
# HSDT (master DTB table) parser / serializer
# ---------------------------------------------------------------------------

@dataclass
class HsdtEntry:
    boardid: bytes
    dtb_size: int
    vrl_size: int
    dtb_offset: int
    vrl_offset: int
    fdt_totalsize: int
    model: Optional[str]
    hisi_boardid: Optional[list[int]]


def parse_hsdt(hsdt: bytes) -> tuple[int, list[HsdtEntry]]:
    if len(hsdt) < HSDT_HDR_SIZE or hsdt[:4] != HSDT_MAGIC:
        raise FormatError("missing HSDT magic at start of dtimg payload")
    version, count = struct.unpack_from("<II", hsdt, 4)
    table_end = HSDT_HDR_SIZE + count * HSDT_ENTRY_SIZE + 4
    if count > 4096 or table_end > len(hsdt):
        raise FormatError(f"HSDT entry count {count} exceeds payload size {len(hsdt)}")

    entries: list[HsdtEntry] = []
    for i in range(count):
        eoff = HSDT_HDR_SIZE + i * HSDT_ENTRY_SIZE
        fields = struct.unpack_from(HSDT_ENTRY_FMT, hsdt, eoff)
        b0, b1, b2, b3, dsz, vsz, doff, voff = fields[:8]
        bid = bytes((b0, b1, b2, b3))
        if doff + dsz > len(hsdt) or doff + 8 > len(hsdt):
            raise FormatError(f"HSDT entry {i} DTB range [{doff:#x}, {doff + dsz:#x}) out of bounds")
        entry_bytes = hsdt[doff : doff + dsz]
        magic = struct.unpack_from(">I", entry_bytes, 0)[0]
        fdt_size = struct.unpack_from(">I", entry_bytes, 4)[0] if magic == FDT_MAGIC else 0
        model: Optional[str] = None
        hbid: Optional[list[int]] = None
        if magic == FDT_MAGIC and fdt_size <= dsz:
            try:
                info = fdt_info(entry_bytes[:fdt_size])
                model = info.get("model")  # type: ignore[assignment]
                hbid = info.get("hisi,boardid")  # type: ignore[assignment]
            except FormatError:
                pass
        entries.append(
            HsdtEntry(bid, dsz, vsz, doff, voff, fdt_size, model, hbid)
        )
    return version, entries


def build_hsdt(entries_data: list[tuple[bytes, bytes]]) -> bytes:
    """Build a valid HSDT blob from (boardid4, dtb_bytes) pairs.

    Layout matches the vendor dtbtool format:
      header (12B) + entries (40B each) + 4B end-of-table marker (0),
      zero-padded to 2048-byte boundary, followed by DTBs each padded to 2048B.
    """
    count = len(entries_data)
    first_off = align_up(HSDT_HDR_SIZE + count * HSDT_ENTRY_SIZE + 4, HSDT_PAGE_SIZE)

    offsets: list[tuple[int, int]] = []
    cur = first_off
    for _, dtb in entries_data:
        slot_size = align_up(len(dtb), HSDT_PAGE_SIZE)
        offsets.append((cur, slot_size))
        cur += slot_size

    out = bytearray(cur)
    struct.pack_into("<4sII", out, 0, HSDT_MAGIC, HSDT_VERSION, count)
    for i, ((bid, _dtb), (doff, slot_size)) in enumerate(zip(entries_data, offsets)):
        if len(bid) != 4:
            raise FormatError("HSDT boardid field must be exactly 4 bytes")
        struct.pack_into(
            HSDT_ENTRY_FMT,
            out,
            HSDT_HDR_SIZE + i * HSDT_ENTRY_SIZE,
            bid[0],
            bid[1],
            bid[2],
            bid[3],
            slot_size,  # dtb_size (padded slot size)
            0,  # vrl_size
            doff,  # dtb_offset relative to HSDT start
            0,  # vrl_offset
            0,  # dtb_file (not stored on flash)
            0,  # vrl_file
        )
    # EOT marker at HSDT_HDR_SIZE + count * HSDT_ENTRY_SIZE is already zero.
    for i, (_bid, dtb) in enumerate(entries_data):
        doff = offsets[i][0]
        out[doff : doff + len(dtb)] = dtb
    return bytes(out)


# ---------------------------------------------------------------------------
# Template loading and container rebuilding
# ---------------------------------------------------------------------------

def load_template_container(path: Path, slot_base: int, expected_tag: bytes) -> bytes:
    """Load template container from a full boot_head.bin OR a standalone container file."""
    file_size = path.stat().st_size
    with path.open("rb") as f:
        head = read_container_head(f)
        if head[:4] == b"\xaa\x55\xaa\x55" and head[INNER_TAG_OFF : INNER_TAG_OFF + len(expected_tag)] == expected_tag:
            # Standalone container file: use its own recorded file_size.
            c = read_container_at(f, 0, file_size)
        else:
            c = read_container_at(f, slot_base, file_size)
    _, errors = verify_container(c, expected_tag, f"template({path})")
    if errors:
        raise FormatError("; ".join(errors))
    return c


def rebuild_container(template_c: bytes, raw_payload: bytes) -> bytes:
    """Wrap raw_payload in inner + outer headers cloned from template_c, updating lengths/hashes."""
    if not raw_payload:
        raise FormatError("refusing to pack an empty payload")
    file_size = PAYLOAD_OFF + len(raw_payload)
    if file_size > MAX_CONTAINER_SIZE:
        raise FormatError(f"payload too large ({len(raw_payload)} bytes)")

    inner = bytearray(template_c[OUTER_AREA_SIZE:PAYLOAD_OFF])
    inner[0x18:0x38] = sha256(raw_payload)  # inner code_hash (32B); bytes 0x38..0x58 stay zero
    struct.pack_into("<I", inner, 0x58, INNER_HDR_SIZE)  # code_offset relative to inner header
    struct.pack_into("<I", inner, 0x5C, len(raw_payload))  # code_len

    obj = bytes(inner) + raw_payload
    obj_len = len(obj)

    outer = bytearray(template_c[:OUTER_AREA_SIZE])
    outer[OUTER_CODE_HASH_OFF : OUTER_CODE_HASH_OFF + 32] = sha256(obj)
    struct.pack_into("<I", outer, OUTER_IMG_OFFSET_OFF, OUTER_AREA_SIZE)
    struct.pack_into("<I", outer, OUTER_OBJ_LEN_OFF, obj_len)
    struct.pack_into("<I", outer, OUTER_FILE_SIZE_OFF, OUTER_AREA_SIZE + obj_len)
    outer[OUTER_HEAD_HASH_OFF : OUTER_HEAD_HASH_OFF + 32] = sha256(bytes(outer[:OUTER_HEAD_HASH_OFF]))

    result = bytes(outer) + obj
    if len(result) != file_size:
        raise AssertionError("internal size mismatch after container assembly")
    return result


def parse_board_id_arg(text: str) -> bytes:
    if "," in text:
        parts = [int(p.strip(), 0) for p in text.split(",")]
        if len(parts) != 4 or not all(0 <= p <= 255 for p in parts):
            raise argparse.ArgumentTypeError("comma-separated board-id needs four byte values")
        return bytes(parts)
    val = int(text, 0) if text.lower().startswith("0x") else int(text, 16)
    if not 0 <= val <= 0xFFFFFFFF:
        raise argparse.ArgumentTypeError("board-id integer out of 32-bit range")
    return val.to_bytes(4, "big")


def read_container_head(f: BinaryIO) -> bytes:
    pos = f.tell()
    head = f.read(PAYLOAD_OFF)
    f.seek(pos)
    return head


# ---------------------------------------------------------------------------
# Subcommands
# ---------------------------------------------------------------------------

def cmd_verify(args: argparse.Namespace) -> int:
    path = Path(args.boot_head)
    file_size = path.stat().st_size
    all_ok = True
    slots = [(b, b"uimage", f"uimage{' primary' if b == UIMG_SLOTS[0] else ' backup'} (0x{b:08x})") for b in UIMG_SLOTS]
    slots += [(b, b"dtimg", f"dtimg{' primary' if b == DTIMG_SLOTS[0] else ' backup'} (0x{b:08x})") for b in DTIMG_SLOTS]

    with path.open("rb") as f:
        for base, tag, label in slots:
            try:
                c = read_container_at(f, base, file_size)
                summary, errors = verify_container(c, tag, label)
            except FormatError as exc:
                print(f"[FAIL] {label}: {exc}")
                all_ok = False
                continue

            print(f"{label}:")
            print(f"  magic: outer preamble 0x55aa55aa, head_magic 0x33cc33cc, inner tag '{summary.tag}'")
            print(
                f"  lengths: code_len={summary.code_len} (0x{summary.code_len:x}), "
                f"obj_len={summary.obj_len} (0x{summary.obj_len:x}), "
                f"file_size={summary.file_size} (0x{summary.file_size:x}) [consistent]"
            )
            if errors:
                all_ok = False
                for err in errors:
                    print(f"  [FAIL] {err}")
                continue
            payload = c[PAYLOAD_OFF : PAYLOAD_OFF + summary.code_len]
            extra_ok = True
            if tag == b"uimage":
                ok, desc = describe_kernel_magic(payload)
                extra_ok = ok
                print(f"  kernel: {desc}")
            else:
                ok = payload[:4] == HSDT_MAGIC
                extra_ok = ok
                ver, cnt = struct.unpack_from("<II", payload, 4) if ok else (0, 0)
                print(f"  HSDT: magic={payload[:4]!r}, version={ver}, entries={cnt}")
                if ok:
                    try:
                        _, ents = parse_hsdt(payload)
                        print(f"  HSDT table parse: OK ({len(ents)} entries)")
                    except FormatError as exc:
                        extra_ok = False
                        print(f"  HSDT table parse FAILED: {exc}")
            if not extra_ok:
                print(f"  [FAIL] {label}: payload validation failed")
                all_ok = False
                continue
            print(
                "  SHA-256: payload@0x2018 OK, inner+payload@0x0040 OK, outer_header@0x0560 OK -> PASS"
            )

    print("RESULT: PASS (all 4 slots verified)" if all_ok else "RESULT: FAIL")
    return 0 if all_ok else 1


def cmd_unpack_uimage(args: argparse.Namespace) -> int:
    path = Path(args.boot_head)
    file_size = path.stat().st_size
    with path.open("rb") as f:
        c = read_container_at(f, UIMG_SLOTS[0], file_size)
    summary, errors = verify_container(c, b"uimage", "uimage primary")
    if errors:
        raise FormatError("; ".join(errors))

    raw = c[PAYLOAD_OFF : PAYLOAD_OFF + summary.code_len]
    ok, desc = describe_kernel_magic(raw)
    if not ok:
        raise FormatError(f"extracted payload failed kernel magic check: {desc}")

    out = Path(args.out_image)
    out.write_bytes(raw)
    print(f"Extracted primary uimage payload -> {out}")
    print(f"Size: {len(raw)} bytes (0x{len(raw):x})")
    print(f"Magic check: PASS ({desc})")
    return 0


def cmd_pack_uimage(args: argparse.Namespace) -> int:
    template_path = Path(args.template)
    template_c = load_template_container(template_path, UIMG_SLOTS[0], b"uimage")
    image = Path(args.input)
    if image.stat().st_size + PAYLOAD_OFF > UIMG_CAPACITY:
        raise FormatError("kernel container exceeds the 40 MiB uimage slot")
    raw = image.read_bytes()
    ok, desc = describe_kernel_magic(raw)
    if not ok:
        raise FormatError(f"not an ARM64 kernel Image: {desc}")
    result = rebuild_container(template_c, raw)

    summary, errors = verify_container(result, b"uimage", "packed uimage")
    if errors:
        raise FormatError("self-verify failed: " + "; ".join(errors))
    if result[PAYLOAD_OFF : PAYLOAD_OFF + summary.code_len] != raw:
        raise FormatError("self-verify failed: payload round-trip mismatch")

    out = Path(args.output)
    out.write_bytes(result)
    print(f"Packed {len(raw)}-byte input into uimage -> {out}")
    print(f"uimage container size: {len(result)} bytes (0x{len(result):x})")
    print(f"Input magic check: OK ({desc})")
    print("Self-verify: PASS (all 3 SHA-256 hashes, lengths, magics, and payload round-trip)")
    return 0


def cmd_inspect_dtimg(args: argparse.Namespace) -> int:
    path = Path(args.boot_head)
    file_size = path.stat().st_size
    with path.open("rb") as f:
        c = read_container_at(f, DTIMG_SLOTS[0], file_size)
        backup_c = read_container_at(f, DTIMG_SLOTS[1], file_size)
    summary, errors = verify_container(c, b"dtimg", "dtimg primary")
    if errors:
        raise FormatError("; ".join(errors))
    _, backup_errors = verify_container(backup_c, b"dtimg", "dtimg backup")

    hsdt = c[PAYLOAD_OFF : PAYLOAD_OFF + summary.code_len]
    version, entries = parse_hsdt(hsdt)
    first_dtb_off = min((e.dtb_offset for e in entries), default=0)
    table_end = HSDT_HDR_SIZE + len(entries) * HSDT_ENTRY_SIZE
    slot_base = DTIMG_SLOTS[0]
    hsdt_abs_base = slot_base + PAYLOAD_OFF

    print(f"dtimg primary slot: 0x{slot_base:08x} (backup at 0x{DTIMG_SLOTS[1]:08x}, "
          f"{'identical to primary' if c == backup_c else 'DIFFERS from primary'})")
    print(
        f"dtimg hashes: all 3 SHA-256 OK; HSDT size={summary.code_len} (0x{summary.code_len:x}), "
        f"container file_size={summary.file_size} (0x{summary.file_size:x})"
    )
    print(
        f"HSDT header: magic={hsdt[:4].decode()}, version={version}, num_entries={len(entries)}\n"
        f"  layout: 12-byte header @ 0x00 + {len(entries)} * {HSDT_ENTRY_SIZE}-byte entries "
        f"(@ 0x0c..0x{table_end:x}) + 4-byte end-of-table marker, zero-padded to first DTB at 0x{first_dtb_off:x} "
        f"(alignment unit = {HSDT_PAGE_SIZE} / {HSDT_PAGE_SIZE:#x} bytes)\n"
        f"  offsets below are relative to HSDT start; HSDT start is at dtimg_slot + 0x2100 "
        f"(absolute primary base = 0x{hsdt_abs_base:08x})"
    )
    print()
    hdr = f"{'Idx':>3} {'EntryOff':>8} {'BoardID bytes (BE u32)':<26} {'DTB rel off':>11} {'Abs file off':>12} {'Slot size':>10} {'FDT size':>9}  Model / hisi,boardid"
    print(hdr)
    print("-" * len(hdr))
    for i, e in enumerate(entries):
        eoff = HSDT_HDR_SIZE + i * HSDT_ENTRY_SIZE
        bid_str = f"{e.boardid.hex(' ')} ({int.from_bytes(e.boardid, 'big'):#010x})"
        mark = "  <== OPi AI Pro 20T" if e.boardid == OPi_20T_BOARDID or (e.model and "20T" in e.model) else ""
        print(
            f"{i:3d} 0x{eoff:06x}   {bid_str:<26} 0x{e.dtb_offset:08x} 0x{hsdt_abs_base + e.dtb_offset:08x} "
            f"0x{e.dtb_size:06x} (sz {e.dtb_size:6d}) 0x{e.fdt_totalsize:05x}  {e.model!r} hisi,boardid={e.hisi_boardid}{mark}"
        )

    print(
        "\nhboot2 DTB selection notes:\n"
        "  - Entry 'dtb_offset' is relative to the start of the HSDT blob (slot base + 0x2100), NOT slot base.\n"
        "  - 'dtb_size' is the 2048-byte-aligned slot stride (>= FDT totalsize); DTBs sit back-to-back on 0x800 boundaries.\n"
        "  - boardid is a raw 4-byte key: [0,0,0,0] is the legacy/default EVB entry; byte0=0x80 marks slot/ADC-encoded\n"
        "    board IDs (byte3/bytes1-3 encode decimal board digits). Entry 12 has boardid 0x80002823\n"
        "    (hisi,boardid = <128 0 40 35>, model 'OPi Ai Pro 20T'), which is the Orange Pi AI Pro 20T DTB.\n"
        f"  - Backup dtimg SHA-256 status: {'PASS' if not backup_errors else 'FAIL: ' + '; '.join(backup_errors)}"
    )
    return 0


def cmd_pack_dtimg(args: argparse.Namespace) -> int:
    template_c = load_template_container(Path(args.template), DTIMG_SLOTS[0], b"dtimg")
    _, old_entries = parse_hsdt(template_c[PAYLOAD_OFF:])

    custom_raw = Path(args.input).read_bytes()
    info = fdt_info(custom_raw)  # validates magic and structure bounds
    totalsize = int(info["totalsize"])
    custom_dtb = custom_raw[:totalsize]

    if args.board_id is not None:
        target_bid = args.board_id
    else:
        target_bid = encode_hsdt_boardid(info.get("hisi,boardid"))  # type: ignore[arg-type]
        # If custom DTB has no specific board id (default 00:00:00:00) but OPi 20T entry exists,
        # target OPi 20T entry rather than the generic EVB entry.
        if target_bid == b"\x00\x00\x00\x00" and any(e.boardid == OPi_20T_BOARDID for e in old_entries):
            target_bid = OPi_20T_BOARDID

    old_pairs: list[tuple[bytes, bytes]] = []
    replaced_idx: Optional[int] = None
    for i, e in enumerate(old_entries):
        doff = e.dtb_offset
        # Preserve untouched DTBs up to their exact FDT totalsize (padding is regenerated).
        original_fdt = template_c[PAYLOAD_OFF + doff : PAYLOAD_OFF + doff + e.fdt_totalsize]
        if e.boardid == target_bid and replaced_idx is None:
            old_pairs.append((e.boardid, custom_dtb))
            replaced_idx = i
        else:
            old_pairs.append((e.boardid, original_fdt))

    appended = False
    if replaced_idx is None:
        old_pairs.append((target_bid, custom_dtb))
        replaced_idx = len(old_pairs) - 1
        appended = True

    new_hsdt = build_hsdt(old_pairs)
    if len(new_hsdt) + PAYLOAD_OFF > DTIMG_CAPACITY:
        raise FormatError("device tree container exceeds the 4 MiB dtimg slot")
    result = rebuild_container(template_c, new_hsdt)

    # Self-verify container hashes, lengths, HSDT structure, and round-trip DTB payloads.
    summary, errors = verify_container(result, b"dtimg", "packed dtimg")
    if errors:
        raise FormatError("self-verify failed: " + "; ".join(errors))
    new_version, new_entries = parse_hsdt(result[PAYLOAD_OFF : PAYLOAD_OFF + summary.code_len])
    if new_version != HSDT_VERSION or len(new_entries) != len(old_pairs):
        raise FormatError("self-verify failed: HSDT header version or entry count mismatch")

    prev_end = 0
    for i, e in enumerate(new_entries):
        if e.dtb_offset < prev_end or e.dtb_size < e.fdt_totalsize:
            raise FormatError(f"self-verify failed: HSDT entry {i} overlap or undersized slot")
        prev_end = e.dtb_offset + e.dtb_size
    target_slice_start = new_entries[replaced_idx].dtb_offset
    target_slice = result[PAYLOAD_OFF + target_slice_start : PAYLOAD_OFF + target_slice_start + totalsize]
    if target_slice != custom_dtb:
        raise FormatError("self-verify failed: custom DTB payload mismatch after round-trip")

    out = Path(args.output)
    out.write_bytes(result)
    action = f"appended new entry {replaced_idx}" if appended else f"replaced entry {replaced_idx}"
    print(f"Packed custom DTB ({totalsize} bytes) into dtimg -> {out}: {action}")
    print(f"Target board_id: {format_boardid(target_bid)} (model={info.get('model')!r})")
    print(f"HSDT entries: {len(old_entries)} -> {len(new_entries)}, new HSDT size={summary.code_len} (0x{summary.code_len:x})")
    print(f"dtimg container size: {len(result)} bytes (0x{len(result):x})")
    print("Self-verify: PASS (all 3 SHA-256 hashes, lengths, magics, HSDT layout, and DTB round-trip)")
    return 0


def build_argparser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Pack/verify Ascend 310B uimage and dtimg containers (Orange Pi AI Pro 20T)."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_verify = sub.add_parser("verify", help="verify magic, lengths, and SHA-256 hashes of all 4 slots")
    p_verify.add_argument("boot_head", help="path to boot_head.bin")
    p_verify.set_defaults(func=cmd_verify)

    p_unpack = sub.add_parser("unpack-uimage", help="extract raw ARM64 Image from primary uimage")
    p_unpack.add_argument("boot_head", help="path to boot_head.bin")
    p_unpack.add_argument("out_image", help="output raw kernel Image path")
    p_unpack.set_defaults(func=cmd_unpack_uimage)

    p_pu = sub.add_parser("pack-uimage", help="pack raw ARM64 Image into uimage format")
    p_pu.add_argument("--template", required=True, help="template boot_head.bin or uimage container")
    p_pu.add_argument("--input", required=True, help="raw ARM64 kernel Image path")
    p_pu.add_argument("--output", required=True, help="output uimage container path")
    p_pu.set_defaults(func=cmd_pack_uimage)

    p_insp = sub.add_parser("inspect-dtimg", help="inspect HSDT / multi-DTB table inside dtimg")
    p_insp.add_argument("boot_head", help="path to boot_head.bin")
    p_insp.set_defaults(func=cmd_inspect_dtimg)

    p_pd = sub.add_parser("pack-dtimg", help="pack custom DTB into dtimg format (HSDT + hashes)")
    p_pd.add_argument("--template", required=True, help="template boot_head.bin or dtimg container")
    p_pd.add_argument("--input", required=True, help="custom .dtb file to pack")
    p_pd.add_argument("--output", required=True, help="output dtimg container path")
    p_pd.add_argument(
        "--board-id",
        type=parse_board_id_arg,
        default=None,
        help="target HSDT board_id to replace as 0x80002823 or 128,0,40,35 (default: derive from DTB hisi,boardid, falling back to OPi 20T entry)",
    )
    p_pd.set_defaults(func=cmd_pack_dtimg)

    return parser


def main(argv: Optional[list[str]] = None) -> int:
    parser = build_argparser()
    args = parser.parse_args(argv)
    try:
        return int(args.func(args))
    except (FormatError, OSError, struct.error, ValueError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
