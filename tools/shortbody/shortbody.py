#!/usr/bin/env python3
"""
scan_by_short_body prototype.

Reproduces the short-body channel from the upstream Signature.cpp
(scan_by_short_body, ~line 814):

  leaf = size <= 256 ? size : function_leaf_size(fn, 128)
  1) exact leaf bytes (no wildcards)
  2) create_signature(leaf) and its {32,24,16,12} truncations (relocation
     wildcards: RIP-relative displacement, relative-branch immediate,
     module-address MOV immediate)
  3) raw prefix up to the first relocation-sensitive instruction, >= 8 bytes

Training validation: every hit in the reference .text must be contained in the
original function. Target validation: hits -> .eh_frame FDE entry; a unique
entry is accepted directly, multiple entries need a unique closest leaf size
(|diff| <= 32); finally target_leaf/source_leaf must be in [0.4, 2.5].

Only stdlib is used. Disassembly comes from objdump; no Capstone/pyelftools.
No RVA is used for resolution. The expected regression RVAs live in
expected_regressions.json and are used only to score the output.
"""

from __future__ import annotations

import argparse
import bisect
import json
import os
import re
import struct
import subprocess
import sys
from dataclasses import dataclass, field


# ---------------------------------------------------------------------------
# ELF reader
# ---------------------------------------------------------------------------

PT_LOAD = 1
SHT_SYMTAB = 2
SHT_NOBITS = 8


@dataclass(frozen=True)
class Section:
    name: str
    sh_type: int
    flags: int
    addr: int
    off: int
    size: int
    link: int


class ELF:
    def __init__(self, path: str):
        self.path = path
        with open(path, "rb") as f:
            self.data = f.read()
        d = self.data
        if d[:4] != b"\x7fELF" or d[4] != 2 or d[5] != 1:
            raise ValueError(f"{path}: not a little-endian ELF64 file")
        self.e_phoff = struct.unpack_from("<Q", d, 0x20)[0]
        self.e_phentsize = struct.unpack_from("<H", d, 0x36)[0]
        self.e_phnum = struct.unpack_from("<H", d, 0x38)[0]
        self.e_shoff = struct.unpack_from("<Q", d, 0x28)[0]
        self.e_shentsize = struct.unpack_from("<H", d, 0x3A)[0]
        self.e_shnum = struct.unpack_from("<H", d, 0x3C)[0]
        self.e_shstrndx = struct.unpack_from("<H", d, 0x3E)[0]

        raw: list[tuple[int, int, int, int, int, int, int]] = []
        for i in range(self.e_shnum):
            o = self.e_shoff + i * self.e_shentsize
            name, typ, flags, addr, off, size, link, _info, _align, _ent = (
                struct.unpack_from("<IIQQQQIIQQ", d, o)
            )
            raw.append((name, typ, flags, addr, off, size, link))
        if self.e_shstrndx >= len(raw):
            raise ValueError(f"{path}: bad shstrndx")
        strtab = raw[self.e_shstrndx]
        self.sections: list[Section] = []
        self._by_name: dict[str, Section] = {}
        for name, typ, flags, addr, off, size, link in raw:
            o = strtab[4] + name
            end = d.index(b"\0", o)
            sname = d[o:end].decode("utf-8", "replace")
            sec = Section(sname, typ, flags, addr, off, size, link)
            self.sections.append(sec)
            self._by_name[sname] = sec

        # Loaded span (upstream ModuleSections::in_module uses the whole range).
        lo, hi = None, None
        for i in range(self.e_phnum):
            o = self.e_phoff + i * self.e_phentsize
            p_type = struct.unpack_from("<I", d, o)[0]
            if p_type != PT_LOAD:
                continue
            p_vaddr = struct.unpack_from("<Q", d, o + 0x10)[0]
            p_memsz = struct.unpack_from("<Q", d, o + 0x28)[0]
            lo = p_vaddr if lo is None else min(lo, p_vaddr)
            hi = p_vaddr + p_memsz if hi is None else max(hi, p_vaddr + p_memsz)
        self.module_lo = lo or 0
        self.module_hi = hi or 0

    def section(self, name: str) -> Section | None:
        return self._by_name.get(name)

    def read_vaddr(self, addr: int, size: int) -> bytes:
        for s in self.sections:
            if s.sh_type == SHT_NOBITS or s.addr == 0:
                continue
            if s.addr <= addr and addr + size <= s.addr + s.size:
                off = s.off + (addr - s.addr)
                return self.data[off : off + size]
        raise ValueError(f"{self.path}: vaddr 0x{addr:x}+{size} is not mapped")


# ---------------------------------------------------------------------------
# .eh_frame / .eh_frame_hdr
# ---------------------------------------------------------------------------

def _read_uleb(d: bytes, pos: int) -> tuple[int, int]:
    value = 0
    shift = 0
    while True:
        b = d[pos]
        pos += 1
        value |= (b & 0x7F) << shift
        if not (b & 0x80):
            return value, pos
        shift += 7


def _read_sleb(d: bytes, pos: int) -> tuple[int, int]:
    value = 0
    shift = 0
    while True:
        b = d[pos]
        pos += 1
        value |= (b & 0x7F) << shift
        shift += 7
        if not (b & 0x80):
            if b & 0x40:
                value -= 1 << shift
            return value, pos


def _decode_eh_value(
    d: bytes, pos: int, enc: int, field_vaddr: int, datarel_base: int
) -> tuple[int, int]:
    """Decode a DW_EH_PE encoded value; returns (value, new_pos)."""
    fmt = enc & 0x0F
    app = enc & 0x70
    if fmt == 0x00:  # absptr
        value = struct.unpack_from("<Q", d, pos)[0]
        pos += 8
    elif fmt == 0x01:  # uleb128
        value, pos = _read_uleb(d, pos)
    elif fmt == 0x02:  # udata2
        value = struct.unpack_from("<H", d, pos)[0]
        pos += 2
    elif fmt == 0x03:  # udata4
        value = struct.unpack_from("<I", d, pos)[0]
        pos += 4
    elif fmt == 0x04:  # udata8
        value = struct.unpack_from("<Q", d, pos)[0]
        pos += 8
    elif fmt == 0x09:  # sleb128
        value, pos = _read_sleb(d, pos)
    elif fmt == 0x0A:  # sdata2
        value = struct.unpack_from("<h", d, pos)[0]
        pos += 2
    elif fmt == 0x0B:  # sdata4
        value = struct.unpack_from("<i", d, pos)[0]
        pos += 4
    elif fmt == 0x0C:  # sdata8
        value = struct.unpack_from("<q", d, pos)[0]
        pos += 8
    else:
        raise ValueError(f"unsupported DW_EH_PE format 0x{fmt:x}")
    if app == 0x10:  # pcrel
        value += field_vaddr
    elif app == 0x30:  # datarel
        value += datarel_base
    elif app not in (0x00,):
        raise ValueError(f"unsupported DW_EH_PE application 0x{app:x}")
    return value, pos


@dataclass
class _CIE:
    fde_encoding: int = 0x1B
    has_z: bool = False


def _parse_cie(elf: ELF, sec: Section, off_in_sec: int) -> _CIE:
    d = elf.data
    base = sec.off
    fa = base + off_in_sec
    length = struct.unpack_from("<I", d, fa)[0]
    end = fa + 4 + length
    if struct.unpack_from("<I", d, fa + 4)[0] != 0:
        raise ValueError("not a CIE")
    pos = fa + 8
    version = d[pos]
    pos += 1
    aug = bytearray()
    while d[pos] != 0:
        aug.append(d[pos])
        pos += 1
    pos += 1
    _, pos = _read_uleb(d, pos)  # code alignment
    _, pos = _read_sleb(d, pos)  # data alignment
    if version == 1:
        pos += 1  # return register
    elif version == 3:
        _, pos = _read_uleb(d, pos)
    cie = _CIE(has_z=bool(aug) and aug[0] == ord("z"))
    if cie.has_z:
        aug_len, pos = _read_uleb(d, pos)
        aug_end = pos + aug_len
        for ch in aug[1:]:
            if ch == ord("R"):
                cie.fde_encoding = d[pos]
                pos += 1
            elif ch == ord("P"):
                enc = d[pos]
                pos += 1
                _, pos = _decode_eh_value(d, pos, enc, sec.addr + (pos - base), sec.addr)
            elif ch == ord("L"):
                pos += 1
            elif ch == ord("S"):
                pass
            else:
                # Unknown augmentation; stop parsing this CIE.
                break
        pos = aug_end
    if end < pos:
        raise ValueError("malformed CIE")
    return cie


def load_fde_ranges(elf: ELF) -> list[tuple[int, int]]:
    """Return sorted (start, end) FDE ranges."""
    eh = elf.section(".eh_frame")
    if not eh:
        raise ValueError(f"{elf.path}: no .eh_frame")
    hdr = elf.section(".eh_frame_hdr")
    pairs: list[tuple[int, int]] = []
    d = elf.data

    if hdr and hdr.size >= 12:
        hb = d[hdr.off : hdr.off + hdr.size]
        if hb[0] != 1:
            raise ValueError("unsupported .eh_frame_hdr version")
        ptr_enc, cnt_enc, tbl_enc = hb[1], hb[2], hb[3]
        pos = 4
        eh_ptr, pos = _decode_eh_value(
            hb, pos, ptr_enc, hdr.addr + pos, hdr.addr
        )
        if eh_ptr != eh.addr:
            raise ValueError("eh_frame_hdr pointer does not match .eh_frame")
        count, pos = _decode_eh_value(hb, pos, cnt_enc, hdr.addr + pos, hdr.addr)
        for _ in range(count):
            start, pos = _decode_eh_value(
                hb, pos, tbl_enc, hdr.addr + pos, hdr.addr
            )
            fde_addr, pos = _decode_eh_value(
                hb, pos, tbl_enc, hdr.addr + pos, hdr.addr
            )
            pairs.append((start, fde_addr))
    else:
        # Sequential .eh_frame walk (fallback).
        base = eh.off
        pos = 0
        cies: dict[int, _CIE] = {}
        while pos + 4 <= eh.size:
            fa = base + pos
            length = struct.unpack_from("<I", d, fa)[0]
            if length == 0:
                break
            if length == 0xFFFFFFFF:
                length = struct.unpack_from("<Q", d, fa + 4)[0]
                hdr_len = 12
            else:
                hdr_len = 4
            cie_id = struct.unpack_from("<I", d, fa + hdr_len)[0]
            if cie_id == 0:
                cies[pos] = _parse_cie(elf, eh, pos)
            else:
                cie_off = pos + hdr_len - cie_id
                cie = cies.get(cie_off)
                if cie is None:
                    cie = _parse_cie(elf, eh, cie_off)
                    cies[cie_off] = cie
                field = fa + hdr_len + 4
                start, p2 = _decode_eh_value(
                    d, field, cie.fde_encoding, eh.addr + (field - base), eh.addr
                )
                rng, _ = _decode_eh_value(
                    d, p2, cie.fde_encoding & 0x0F, eh.addr + (p2 - base), eh.addr
                )
                pairs.append((start, 0))
                pairs[-1] = (start, start + rng)
            pos += hdr_len + length
        pairs = [(s, e) for s, e in pairs if e > s]
        pairs.sort()
        return pairs

    ranges: list[tuple[int, int]] = []
    cie_cache: dict[int, _CIE] = {}
    for start, fde_addr in pairs:
        fa = eh.off + (fde_addr - eh.addr)
        length = struct.unpack_from("<I", d, fa)[0]
        hdr_len = 12 if length == 0xFFFFFFFF else 4
        cie_ptr = struct.unpack_from("<I", d, fa + hdr_len)[0]
        cie_off = (fde_addr - eh.addr) + hdr_len - cie_ptr
        cie = cie_cache.get(cie_off)
        if cie is None:
            cie = _parse_cie(elf, eh, cie_off)
            cie_cache[cie_off] = cie
        field = fa + hdr_len + 4
        decoded_start, p2 = _decode_eh_value(
            d, field, cie.fde_encoding, eh.addr + (field - eh.off), eh.addr
        )
        rng, _ = _decode_eh_value(
            d, p2, cie.fde_encoding & 0x0F, eh.addr + (p2 - eh.off), eh.addr
        )
        r = decoded_start + rng
        if r <= decoded_start:
            continue
        ranges.append((decoded_start, r))
    ranges.sort()
    return ranges


def section_strings(elf: ELF, name: str) -> str:
    sec = elf.section(name)
    if not sec:
        return ""
    raw = elf.data[sec.off : sec.off + sec.size]
    parts = [p.decode("utf-8", "replace") for p in raw.split(b"\0")]
    return " | ".join(p for p in parts if p)


class FunctionTable:
    def __init__(self, ranges: list[tuple[int, int]]):
        self.starts = [s for s, _ in ranges]
        self.ends = [e for _, e in ranges]

    def containing(self, addr: int) -> tuple[int, int] | None:
        i = bisect.bisect_right(self.starts, addr) - 1
        if i >= 0 and addr < self.ends[i]:
            return self.starts[i], self.ends[i]
        return None

    def entry(self, addr: int) -> int | None:
        r = self.containing(addr)
        return r[0] if r else None


# ---------------------------------------------------------------------------
# objdump instruction stream
# ---------------------------------------------------------------------------

OBJDUMP = os.environ.get("OBJDUMP", "objdump")


@dataclass(frozen=True)
class Insn:
    addr: int
    raw: bytes
    mnemonic: str
    ops: str

    @property
    def size(self) -> int:
        return len(self.raw)


class Disasm:
    def __init__(self, path: str):
        self.path = path
        self._cache: dict[tuple[int, int], list[Insn]] = {}

    def range(self, start: int, end: int) -> list[Insn]:
        key = (start, end)
        if key in self._cache:
            return self._cache[key]
        cmd = [
            OBJDUMP,
            "-d",
            "--insn-width=16",
            f"--start-address=0x{start:x}",
            f"--stop-address=0x{end:x}",
            self.path,
        ]
        out = subprocess.check_output(cmd, text=True, errors="replace")
        insns: list[Insn] = []
        for line in out.splitlines():
            parts = line.split("\t")
            if len(parts) < 3:
                continue
            head = parts[0].strip()
            if not head.endswith(":"):
                continue
            try:
                addr = int(head[:-1], 16)
            except ValueError:
                continue
            try:
                raw = bytes(int(x, 16) for x in parts[1].split())
            except ValueError:
                continue
            if not raw:
                continue
            text = parts[2].strip()
            pieces = text.split(None, 1)
            mnemonic = pieces[0]
            ops = pieces[1] if len(pieces) > 1 else ""
            insns.append(Insn(addr, raw, mnemonic, ops))
        self._cache[key] = insns
        return insns


# ---------------------------------------------------------------------------
# create_signature / leaf helpers
# ---------------------------------------------------------------------------

RET_MNEMONICS = {"ret", "retq", "retf", "retfq"}


def _int_hex(s: str) -> int:
    return int(s, 16)


def _is_direct_branch(mnemonic: str, ops: str) -> bool:
    mn = mnemonic
    if mn.endswith("q") and mn[:-1] in ("call", "jmp"):
        mn = mn[:-1]
    if ops.startswith("*"):
        return False
    if not re.match(r"^[0-9a-f]+(?:\s|$)", ops):
        return False
    if mn in ("call", "jmp", "loop", "loope", "loopne", "jrcxz", "jecxz"):
        return True
    return bool(re.fullmatch(r"j[a-z]+", mn))


def _wildcard_rip(raw: bytearray, mask: bytearray, ops: str) -> None:
    m = re.search(r"(-?0x[0-9a-f]+)\(%rip\)", ops)
    if not m:
        return
    disp = _int_hex(m.group(1))
    if disp >= 1 << 31:
        disp -= 1 << 32
    packed = struct.pack("<i", disp)
    offs = [i for i in range(len(raw) - 3) if raw[i : i + 4] == packed]
    if offs:
        off = offs[0]
        mask[off : off + 4] = b"\x01" * 4
    elif len(raw) >= 4:
        mask[-4:] = b"\x01" * 4


def _wildcard_branch_imm(raw: bytearray, mask: bytearray) -> None:
    b0 = raw[0]
    if 0x70 <= b0 <= 0x7F or b0 == 0xEB or 0xE0 <= b0 <= 0xE3:
        n = 1
    elif b0 == 0x0F and len(raw) >= 2 and 0x80 <= raw[1] <= 0x8F:
        n = 4
    elif b0 in (0xE8, 0xE9):
        n = 4
    else:
        n = 1 if len(raw) == 2 else 4
    mask[max(0, len(raw) - n) :] = b"\x01" * min(n, len(raw))


def _wildcard_module_imm(
    raw: bytearray, mask: bytearray, mnemonic: str, ops: str, lo: int, hi: int
) -> None:
    if not mnemonic.startswith("mov") or not ops.startswith("$") or "," not in ops:
        return
    src, dst = ops.split(",", 1)
    if not dst.strip().startswith("%"):
        return
    try:
        value = _int_hex(src[1:].strip())
    except ValueError:
        return
    if not (lo <= value <= hi):
        return
    if mnemonic.startswith("movabs"):
        n = 8
    elif mnemonic.endswith("b"):
        n = 1
    elif mnemonic.endswith("w"):
        n = 2
    elif mnemonic.endswith("l") or mnemonic.endswith("q"):
        n = 4
    else:
        n = 8 if len(raw) >= 10 else 4
    mask[max(0, len(raw) - n) :] = b"\x01" * min(n, len(raw))


def create_signature(
    insns_by_addr: dict[int, Insn],
    start: int,
    size: int,
    lo: int,
    hi: int,
) -> list[int | None]:
    """Instruction-level byte pattern, ? for relocation-sensitive bytes."""
    out: list[int | None] = []
    addr = start
    end = start + size
    while addr < end:
        insn = insns_by_addr.get(addr)
        if insn is None or insn.addr + insn.size > end:
            break
        raw = bytearray(insn.raw)
        mask = bytearray(len(raw))
        _wildcard_rip(raw, mask, insn.ops)
        if _is_direct_branch(insn.mnemonic, insn.ops):
            _wildcard_branch_imm(raw, mask)
        _wildcard_module_imm(raw, mask, insn.mnemonic, insn.ops, lo, hi)
        out.extend(None if mask[i] else raw[i] for i in range(len(raw)))
        addr += insn.size
    # upstream trim(): strip wildcards at both string ends
    while out and out[0] is None:
        out.pop(0)
    while out and out[-1] is None:
        out.pop()
    return out


def _leaf_size(
    insns_by_addr: dict[int, Insn], start: int, end: int, cap: int
) -> int:
    limit = min(end, start + cap) if cap else end
    addr = start
    while addr < limit:
        insn = insns_by_addr.get(addr)
        if insn is None or insn.addr + insn.size > limit:
            break
        if insn.mnemonic in RET_MNEMONICS:
            return insn.addr + insn.size - start
        if insn.mnemonic in ("jmp", "jmpq") and _is_direct_branch(
            insn.mnemonic, insn.ops
        ):
            m = re.match(r"^([0-9a-f]+)", insn.ops)
            if m:
                target = int(m.group(1), 16)
                if target < start or target >= end:
                    return insn.addr + insn.size - start
        addr += insn.size
    return max(0, limit - start)


def _reloc_free_prefix_len(
    insns_by_addr: dict[int, Insn], start: int, leaf: int, cap: int = 16
) -> int:
    length = 0
    addr = start
    end = start + leaf
    while addr < end:
        insn = insns_by_addr.get(addr)
        if insn is None or insn.addr + insn.size > end:
            break
        if length + insn.size > cap:
            break
        reloc = insn.mnemonic in ("call", "callq", "jmp", "jmpq")
        reloc = reloc or "(%rip)" in insn.ops
        if insn.mnemonic.startswith("mov") and "$" in insn.ops:
            # Conservative: no module context, end at any register immediate.
            reloc = True
        if reloc:
            break
        length += insn.size
        addr += insn.size
    return length


# ---------------------------------------------------------------------------
# Pattern scanning
# ---------------------------------------------------------------------------

def pattern_bytes(pat: list[int | None]) -> bytes:
    return bytes(0 if b is None else b for b in pat)


def pattern_text(pat: list[int | None]) -> str:
    return " ".join("??" if b is None else f"{b:02x}" for b in pat)


def _fixed_run(pat: list[int | None]) -> tuple[int, int]:
    """Longest contiguous fixed run: (offset, length)."""
    best_off, best_len = 0, 0
    i = 0
    while i < len(pat):
        if pat[i] is None:
            i += 1
            continue
        j = i
        while j < len(pat) and pat[j] is not None:
            j += 1
        if j - i > best_len:
            best_off, best_len = i, j - i
        i = j
    return best_off, best_len


def pattern_matches(pat: list[int | None], hay: bytes, pos: int) -> bool:
    if pos < 0 or pos + len(pat) > len(hay):
        return False
    for i, b in enumerate(pat):
        if b is not None and hay[pos + i] != b:
            return False
    return True


def find_all(pat: list[int | None], hay: bytes) -> list[int]:
    if not pat:
        return []
    if all(b is not None for b in pat):
        needle = bytes(b for b in pat)
        out: list[int] = []
        pos = hay.find(needle)
        while pos != -1:
            out.append(pos)
            pos = hay.find(needle, pos + 1)
        return out
    off, run_len = _fixed_run(pat)
    if run_len >= 2:
        needle = bytes(pat[off : off + run_len])
        out = []
        seen = set()
        pos = hay.find(needle)
        while pos != -1:
            cand = pos - off
            if cand not in seen and pattern_matches(pat, hay, cand):
                seen.add(cand)
                out.append(cand)
            pos = hay.find(needle, pos + 1)
        out.sort()
        return out
    # Fallback: anchor on any fixed byte; patterns this weak are rare.
    fixed = next((b for b in pat if b is not None), None)
    if fixed is None:
        return []
    out = []
    pos = hay.find(bytes([fixed]))
    while pos != -1:
        cand = pos - pat.index(fixed)
        if pattern_matches(pat, hay, cand):
            out.append(cand)
        pos = hay.find(bytes([fixed]), pos + 1)
    return sorted(set(out))


# ---------------------------------------------------------------------------
# main algorithm
# ---------------------------------------------------------------------------

@dataclass
class CandidateResult:
    kind: str
    pattern: list[int | None]
    train_hits: int = 0
    train_ok: bool = False
    target_hits: int = 0
    entries: int = 0
    best_diff: int | None = None
    ties: int | None = None
    outcome: str = ""
    rva: int | None = None
    match: int | None = None
    size_target: int | None = None
    target_leaf: int | None = None


@dataclass
class FunctionResult:
    name: str
    tier: str
    resolved: bool = False
    rva: int | None = None
    rejected_rva: int | None = None
    pattern_kind: str = ""
    pattern: str = ""
    pattern_offset: int | None = None
    hits: int = 0
    train_hits: int = 0
    entries: int = 0
    tie_diff: int | None = None
    target_leaf: int | None = None
    size_ref: int = 0
    size_target: int | None = None
    reason: str = ""
    candidates: list[CandidateResult] = field(default_factory=list)


class ShortBodyMatcher:
    def __init__(
        self,
        ref_json: str,
        ref_so: str,
        target: str,
        clues: str,
        limit_rva: int | None = None,
        accept_size_equal: bool = False,
    ):
        self.ref_elf = ELF(ref_so)
        self.target_elf = ELF(target)
        self.ref_disasm = Disasm(ref_so)
        self.target_disasm = Disasm(target)
        self.ref_comment = section_strings(self.ref_elf, ".comment")
        self.target_comment = section_strings(self.target_elf, ".comment")
        self.limit_rva = limit_rva
        self.accept_size_equal = accept_size_equal

        with open(ref_json, "r", encoding="utf-8") as f:
            ref_doc = json.load(f)
        self.ref_version = ref_doc.get("lua_version", "")
        self.ref_functions: dict[str, dict] = {
            fn["name"]: fn for fn in ref_doc["functions"]
        }

        ref_text = self.ref_elf.section(".text")
        if ref_text is None:
            raise ValueError("reference .so has no .text")
        self.ref_text = ref_text
        self.ref_text_bytes = self.ref_elf.data[ref_text.off : ref_text.off + ref_text.size]
        self.ref_text_base = ref_text.addr
        self.ref_text_end = ref_text.addr + ref_text.size

        tgt_text = self.target_elf.section(".text")
        if tgt_text is None:
            raise ValueError("target has no .text")
        self.target_text = tgt_text
        self.target_text_bytes = self.target_elf.data[
            tgt_text.off : tgt_text.off + tgt_text.size
        ]
        self.target_text_base = tgt_text.addr
        self.target_text_end = tgt_text.addr + tgt_text.size
        self.fde = FunctionTable(load_fde_ranges(self.target_elf))

        # Reference function ranges for training-side containment checks.
        rr = []
        for fn in self.ref_functions.values():
            s = int(fn["start"], 16)
            e = int(fn["end"], 16)
            if e > s:
                rr.append((s, e))
        rr.sort()
        self.ref_ranges = rr
        self.ref_starts = [s for s, _ in rr]

        # One disassembly of the whole reference .text is cheap (~30k insns).
        self.ref_insns_list = self.ref_disasm.range(self.ref_text_base, self.ref_text_end)
        self.ref_insns = {i.addr: i for i in self.ref_insns_list}
        self.ref_insn_addrs = sorted(self.ref_insns)

        with open(clues, "r", encoding="utf-8") as f:
            clue_doc = json.load(f)
        self.clue_doc = clue_doc
        self.clues: dict[str, dict] = clue_doc["apis"]

        self._train_cache: dict[tuple[int | None, ...], list[int]] = {}
        self._target_cache: dict[tuple[int | None, ...], list[int]] = {}
        self._target_leaf_cache: dict[tuple[int, int], int] = {}

    # -- reference helpers -------------------------------------------------

    def ref_containing(self, addr: int) -> tuple[int, int] | None:
        i = bisect.bisect_right(self.ref_starts, addr) - 1
        if i >= 0 and addr < self.ref_ranges[i][1]:
            return self.ref_ranges[i]
        return None

    def source_leaf(self, fn: dict) -> int:
        start = int(fn["start"], 16)
        end = int(fn["end"], 16)
        size = end - start
        if size <= 256:
            return size
        return _leaf_size(self.ref_insns, start, end, 128)

    def target_leaf(self, entry: int, end: int) -> int:
        key = (entry, end)
        if key in self._target_leaf_cache:
            return self._target_leaf_cache[key]
        limit = min(end, entry + 128)
        insns = self.target_disasm.range(entry, limit)
        insns_by_addr = {i.addr: i for i in insns}
        leaf = _leaf_size(insns_by_addr, entry, end, 128)
        self._target_leaf_cache[key] = leaf
        return leaf

    # -- scans -------------------------------------------------------------

    def train_hits(self, pat: list[int | None]) -> list[int]:
        key = tuple(pat)
        if key not in self._train_cache:
            self._train_cache[key] = [
                self.ref_text_base + p
                for p in find_all(pat, self.ref_text_bytes)
            ]
        return self._train_cache[key]

    def target_hits(self, pat: list[int | None]) -> list[int]:
        key = tuple(pat)
        if key not in self._target_cache:
            hits = [
                self.target_text_base + p
                for p in find_all(pat, self.target_text_bytes)
            ]
            if self.limit_rva is not None:
                hits = [h for h in hits if h >= self.limit_rva]
            self._target_cache[key] = hits
        return self._target_cache[key]

    def candidates_for(self, fn: dict, leaf: int) -> list[tuple[str, list[int | None]]]:
        start = int(fn["start"], 16)
        raw = self.ref_elf.read_vaddr(start, leaf)
        tries: list[tuple[str, list[int | None]]] = [
            ("whole", [b for b in raw])
        ]
        sizes = [leaf]
        for s in (32, 24, 16, 12):
            if s < leaf and s >= 12:
                sizes.append(s)
        for s in sizes:
            sig = create_signature(
                self.ref_insns,
                start,
                s,
                self.ref_elf.module_lo,
                self.ref_elf.module_hi,
            )
            if sig:
                tries.append((f"sig{s}", sig))
        prefix_len = _reloc_free_prefix_len(self.ref_insns, start, leaf, 16)
        if prefix_len >= 8:
            tries.append(("prefix", [b for b in raw[:prefix_len]]))
        return tries

    def attempt(self, name: str, tier: str = "") -> FunctionResult:
        fn = self.ref_functions.get(name)
        if fn is None:
            return FunctionResult(name, tier, reason="参考实现无此函数")
        size_ref = int(fn["end"], 16) - int(fn["start"], 16)
        leaf = self.source_leaf(fn)
        res = FunctionResult(name, tier, size_ref=size_ref)
        if leaf == 0 or leaf > 256:
            res.reason = "leaf 越界"
            return res

        best_failure: CandidateResult | None = None
        seen_patterns: set[tuple[int | None, ...]] = set()
        for kind, pat in self.candidates_for(fn, leaf):
            if not pat or all(b is None for b in pat):
                continue
            pkey = tuple(pat)
            if pkey in seen_patterns:
                # Same byte/relocation pattern; outcome would be identical.
                continue
            seen_patterns.add(pkey)
            cand = CandidateResult(kind, pat)
            res.candidates.append(cand)

            hits = self.train_hits(pat)
            cand.train_hits = len(hits)
            target_start = int(fn["start"], 16)
            train_ok = bool(hits)
            for h in hits:
                r = self.ref_containing(h)
                if r is None or r[0] != target_start:
                    train_ok = False
                    break
            cand.train_ok = train_ok
            if not hits:
                cand.outcome = "训练集 0 命中"
                if best_failure is None:
                    best_failure = cand
                continue
            if not train_ok:
                cand.outcome = "训练集命中不唯一"
                if best_failure is None:
                    best_failure = cand
                continue

            target_hits = self.target_hits(pat)
            cand.target_hits = len(target_hits)
            entries: dict[int, int] = {}
            for h in target_hits:
                r = self.fde.containing(h)
                if r is None:
                    continue
                entry, _end = r
                if entry < self.target_text_base:
                    continue
                if self.limit_rva is not None and entry < self.limit_rva:
                    continue
                if entry not in entries or h < entries[entry]:
                    entries[entry] = h
            cand.entries = len(entries)
            if not entries:
                cand.outcome = "0 命中"
                if best_failure is None or best_failure.target_hits == 0:
                    best_failure = cand
                continue

            if len(entries) == 1:
                entry, match = next(iter(entries.items()))
                diff = 0
                ties = 1
            else:
                best_diff = None
                ties = 0
                entry = 0
                match = 0
                for e, m in entries.items():
                    rng = self.fde.containing(e)
                    end = rng[1] if rng else e + 1
                    tleaf = self.target_leaf(e, end)
                    if tleaf == 0:
                        continue
                    d = abs(tleaf - leaf)
                    if best_diff is None or d < best_diff:
                        best_diff = d
                        ties = 1
                        entry, match = e, m
                    elif d == best_diff:
                        ties += 1
                diff = best_diff if best_diff is not None else 1 << 30
                if entry == 0 or ties != 1:
                    cand.best_diff = diff
                    cand.ties = ties
                    cand.rva = entry or None
                    cand.outcome = "多 entry 且 ties>1"
                    best_failure = cand
                    continue
                if diff > 32:
                    cand.best_diff = diff
                    cand.ties = ties
                    cand.rva = entry
                    cand.outcome = "尺寸差 >32"
                    best_failure = cand
                    continue
            cand.best_diff = diff
            cand.ties = ties

            rng = self.fde.containing(entry)
            end = rng[1] if rng else entry + 1
            tleaf = self.target_leaf(entry, end)
            cand.target_leaf = tleaf
            if tleaf > 0 and leaf > 0:
                ratio = tleaf / leaf
                if ratio < 0.4 or ratio > 2.5:
                    fn_size = int(fn["end"], 16) - int(fn["start"], 16)
                    if not (self.accept_size_equal and end - entry == fn_size):
                        cand.outcome = "比例越界"
                        cand.size_target = end - entry
                        cand.rva = entry
                        best_failure = cand
                        continue

            cand.outcome = "resolved"
            cand.rva = entry
            cand.match = match
            cand.size_target = end - entry
            res.resolved = True
            res.rva = entry
            res.pattern_kind = kind
            res.pattern = pattern_text(pat)
            res.pattern_offset = entry - match
            res.hits = cand.target_hits
            res.train_hits = cand.train_hits
            res.entries = cand.entries
            res.tie_diff = diff
            res.size_target = cand.size_target
            res.target_leaf = cand.target_leaf
            return res

        if best_failure is not None:
            res.reason = best_failure.outcome or "无可用候选"
            res.rejected_rva = best_failure.rva
            res.hits = best_failure.target_hits
            res.train_hits = best_failure.train_hits
            res.entries = best_failure.entries
            res.tie_diff = best_failure.best_diff
            res.size_target = best_failure.size_target
            res.target_leaf = best_failure.target_leaf
            if best_failure.pattern:
                res.pattern = pattern_text(best_failure.pattern)
                res.pattern_kind = best_failure.kind
        else:
            res.reason = "无可用候选"
        return res


# ---------------------------------------------------------------------------
# report
# ---------------------------------------------------------------------------

TIER_ORDER = {"A": 0, "B": 1, "C1": 2, "C2": 3, "M": 4}


def write_outputs(
    matcher: ShortBodyMatcher,
    results: dict[str, FunctionResult],
    expected: dict[str, int],
    out_dir: str,
    target_path: str,
    ref_json: str,
    ref_so: str,
    clues_path: str,
) -> None:
    clues = matcher.clues
    names = sorted(clues)
    all_results = [results[n] for n in names]

    def count_resolved(ns: list[str]) -> int:
        return sum(1 for n in ns if results[n].resolved)

    tiers: dict[str, dict[str, int]] = {}
    for tier in ("A", "B", "C1", "C2", "M", None):
        ns = [n for n in names if clues[n].get("tier") == tier] if tier else [
            n for n in names if clues[n].get("tier") not in TIER_ORDER
        ]
        if not ns:
            continue
        key = tier or "?"
        tiers[key] = {"total": len(ns), "resolved": count_resolved(ns)}

    c2 = [n for n in names if clues[n].get("tier") == "C2"]
    required = ["lua_gettop", "lua_close", "lua_gc", "lua_pushnil"]
    regressions = []
    for n, want in expected.items():
        r = results.get(n) or matcher.attempt(n)
        results[n] = r
        regressions.append(
            {
                "name": n,
                "expected_rva": want,
                "resolved_rva": r.rva,
                "pass": r.resolved and r.rva == want,
                "pattern_kind": r.pattern_kind,
                "reason": r.reason,
            }
        )
    regressions.sort(key=lambda x: x["name"])

    summary = {
        "total_apis": len(names),
        "resolved": count_resolved(names),
        "c2_total": len(c2),
        "c2_resolved": count_resolved(c2),
        "c2_resolved_names": [n for n in c2 if results[n].resolved],
        "by_tier": tiers,
        "regressions_passed": sum(1 for r in regressions if r["pass"]),
        "regressions_total": len(regressions),
        "required": {
            n: {
                "resolved": results[n].resolved,
                "rva": results[n].rva,
                "reason": results[n].reason,
            }
            for n in required
        },
    }

    doc = {
        "algorithm": "scan_by_short_body prototype (whole/sig/prefix + FDE disambiguation)",
        "options": {"accept_size_equal": matcher.accept_size_equal},
        "reference": {
            "json": ref_json,
            "so": ref_so,
            "lua_version": matcher.ref_version,
            "comment": matcher.ref_comment,
            "text": [matcher.ref_text_base, matcher.ref_text_end],
        },
        "target": {
            "path": target_path,
            "comment": matcher.target_comment,
            "text": [matcher.target_text_base, matcher.target_text_end],
            "fde_count": len(matcher.fde.starts),
            "limit_rva": matcher.limit_rva,
        },
        "clues": clues_path,
        "summary": summary,
        "regressions": regressions,
        "results": [
            {
                "name": r.name,
                "tier": r.tier,
                "resolved": r.resolved,
                "rva": r.rva,
                "rejected_rva": r.rejected_rva,
                "pattern_kind": r.pattern_kind,
                "pattern": r.pattern,
                "pattern_offset": r.pattern_offset,
                "hits": r.hits,
                "train_hits": r.train_hits,
                "entries": r.entries,
                "tie_diff": r.tie_diff,
                "size_ref": r.size_ref,
                "size_target": r.size_target,
                "target_leaf": r.target_leaf,
                "reason": r.reason,
                "candidates": [
                    {
                        "kind": c.kind,
                        "train_hits": c.train_hits,
                        "train_ok": c.train_ok,
                        "target_hits": c.target_hits,
                        "entries": c.entries,
                        "best_diff": c.best_diff,
                        "ties": c.ties,
                        "target_leaf": c.target_leaf,
                        "outcome": c.outcome,
                        "rva": c.rva,
                    }
                    for c in r.candidates
                ],
            }
            for r in all_results
        ],
    }

    os.makedirs(out_dir, exist_ok=True)
    json_path = os.path.join(out_dir, "shortbody-result.json")
    with open(json_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(doc, f, ensure_ascii=False, indent=2, sort_keys=True)
        f.write("\n")

    def fmt_rva(v: int | None) -> str:
        return "-" if v is None else f"0x{v:x}"

    lines: list[str] = []
    lines.append("# scan_by_short_body prototype report")
    lines.append("")
    lines.append(f"- reference: `{ref_so}` ({matcher.ref_version})")
    lines.append(
        f"- reference .text: 0x{matcher.ref_text_base:x}..0x{matcher.ref_text_end:x}"
    )
    lines.append(f"- target: `{target_path}`")
    lines.append(
        f"- target .text: 0x{matcher.target_text_base:x}..0x{matcher.target_text_end:x}, "
        f"{len(matcher.fde.starts)} FDEs"
    )
    lines.append(f"- clue list: `{clues_path}`")
    lines.append(f"- reference compiler: `{matcher.ref_comment or 'unknown'}`")
    lines.append(f"- target compiler: `{matcher.target_comment or 'unknown'}`")
    if matcher.limit_rva is not None:
        lines.append(f"- scan lower bound: 0x{matcher.limit_rva:x}")
    lines.append("")
    lines.append("## Summary")
    lines.append("")
    lines.append(
        f"- 104-clue coverage: **{summary['resolved']}/{summary['total_apis']}** resolved"
    )
    lines.append(
        f"- C2 (pure accessors): **{summary['c2_resolved']}/{summary['c2_total']}** resolved"
    )
    for tier in ("A", "B", "C1", "C2", "M"):
        if tier in tiers:
            lines.append(
                f"- tier {tier}: {tiers[tier]['resolved']}/{tiers[tier]['total']}"
            )
    lines.append(
        f"- regressions: {summary['regressions_passed']}/{summary['regressions_total']} same RVA"
    )
    lines.append("")
    lines.append("## Regressions")
    lines.append("")
    lines.append("| name | resolved | expected rva | actual rva | pattern_kind | reason | pass |")
    lines.append("|---|---|---|---|---|---|---|")
    for r in regressions:
        lines.append(
            f"| {r['name']} | {'y' if r['resolved_rva'] is not None else 'n'} | "
            f"{fmt_rva(r['expected_rva'])} | {fmt_rva(r['resolved_rva'])} | "
            f"{r['pattern_kind'] or '-'} | {r['reason'] or '-'} | "
            f"{'PASS' if r['pass'] else 'FAIL'} |"
        )
    lines.append("")
    lines.append("## Required probes")
    lines.append("")
    lines.append("| name | resolved | rva | reason |")
    lines.append("|---|---|---|---|")
    for n in required:
        r = results[n]
        lines.append(
            f"| {n} | {'y' if r.resolved else 'n'} | {fmt_rva(r.rva)} | "
            f"{r.reason or '-'} |"
        )
    lines.append("")
    lines.append("## All clue APIs")
    lines.append("")
    lines.append(
        "| name | tier | resolved | rva | pattern_kind | hits | entries | "
        "tie_diff | size_ref | size_target | reason |"
    )
    lines.append("|---|---|---|---|---|---|---|---|---|---|---|")
    for r in all_results:
        lines.append(
            f"| {r.name} | {r.tier or '?'} | {'y' if r.resolved else 'n'} | "
            f"{fmt_rva(r.rva)} | {r.pattern_kind or '-'} | {r.hits if r.hits else '-'} | "
            f"{r.entries if r.entries else '-'} | "
            f"{r.tie_diff if r.tie_diff is not None else '-'} | {r.size_ref} | "
            f"{r.size_target if r.size_target is not None else '-'} | "
            f"{r.reason or '-'} |"
        )
    lines.append("")
    md_path = os.path.join(out_dir, "shortbody-report.md")
    with open(md_path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))

    print(
        f"resolved {summary['resolved']}/{summary['total_apis']} "
        f"(C2 {summary['c2_resolved']}/{summary['c2_total']}), "
        f"regressions {summary['regressions_passed']}/{summary['regressions_total']}"
    )
    print(f"wrote {json_path}")
    print(f"wrote {md_path}")


def main(argv: list[str] | None = None) -> int:
    here = os.path.dirname(os.path.abspath(__file__))
    root = os.path.dirname(os.path.dirname(here))
    default_so = os.path.join(root, "artifacts", "liblua51ref-gcc9.so")
    default_json = os.path.join(root, "artifacts", "ref-functions-gcc9.json")
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "--ref-json",
        default=default_json,
        help="reference function table (default: artifacts/ref-functions-gcc9.json)",
    )
    ap.add_argument(
        "--ref-so",
        default=default_so,
        help="reference .so (default: artifacts/liblua51ref-gcc9.so)",
    )
    ap.add_argument(
        "--target",
        default="/home/jerry/source/dst-server/bin64/"
        "dontstarve_dedicated_server_nullrenderer_x64",
    )
    ap.add_argument(
        "--clues", default=os.path.join(root, "docs", "clues_server.json")
    )
    ap.add_argument(
        "--expected", default=os.path.join(here, "expected_regressions.json")
    )
    ap.add_argument(
        "--limit-rva",
        default=None,
        help="optional lower bound for target scans (upstream targetLuaModuleBase)",
    )
    ap.add_argument(
        "--accept-size-equal",
        action="store_true",
        help="experimental: also accept when |FDE| == |source function| even if "
        "the asymmetric leaf ratio is out of range",
    )
    ap.add_argument("--out-dir", default=here)
    args = ap.parse_args(argv)

    # Canonicalize inputs so output bytes do not depend on how a path was typed.
    args.ref_json = os.path.realpath(args.ref_json)
    args.ref_so = os.path.realpath(args.ref_so)
    args.target = os.path.realpath(args.target)
    args.clues = os.path.realpath(args.clues)

    with open(args.expected, "r", encoding="utf-8") as f:
        expected = {k: int(v, 16) for k, v in json.load(f).items()}

    matcher = ShortBodyMatcher(
        args.ref_json,
        args.ref_so,
        args.target,
        args.clues,
        int(args.limit_rva, 16) if args.limit_rva else None,
        args.accept_size_equal,
    )
    results: dict[str, FunctionResult] = {}
    for name in sorted(matcher.clues):
        results[name] = matcher.attempt(name, matcher.clues[name].get("tier", ""))
    write_outputs(
        matcher,
        results,
        expected,
        args.out_dir,
        args.target,
        args.ref_json,
        args.ref_so,
        args.clues,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
