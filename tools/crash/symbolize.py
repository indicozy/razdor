#!/usr/bin/env python3
"""Turn the `razdor+0x<offset>` frames of a native crash report into function and line.

Usage: symbolize.py <binary> [report.txt]   (the report is read from stdin without the file)

The binary is the copy kept by the dist scripts under $RAZDOR_SYMBOLS_DIR/<version>/<platform>/
(see tools/crash/README.md). Each `razdor+0x<hex>` is an offset from the module base the game
recorded; it is turned into the address the binary's symbols use:
  ELF (Linux, Android):  offset + the first PT_LOAD's vaddr rounded down to its alignment (0 for PIE)
  PE (Windows):          offset + ImageBase
  Mach-O (macOS):        offset + the __TEXT segment's vmaddr (0x100000000 for executables)
Then llvm-addr2line (or addr2line) looks them up in one call.

Return addresses: every frame after the first one is a return address, which points past the call,
so 1 is subtracted before the lookup (the first frame is the faulting instruction, looked up as is).

Python 3 standard library only.
"""

import re
import shutil
import struct
import subprocess
import sys

FRAME = re.compile(r"razdor\+0x([0-9a-fA-F]+)")
PT_LOAD = 1
LC_SEGMENT_64 = 0x19
MACHO_TEXT_BASE = 0x100000000


def elf_bias(data):
    """Address to add to a PIE/ELF offset: the lowest PT_LOAD vaddr rounded down to its alignment."""
    ei_class = data[4]
    if ei_class == 2:  # ELFCLASS64
        phoff, = struct.unpack_from("<Q", data, 0x20)
        phentsize, phnum = struct.unpack_from("<HH", data, 0x36)
    elif ei_class == 1:  # ELFCLASS32
        phoff, = struct.unpack_from("<I", data, 0x1C)
        phentsize, phnum = struct.unpack_from("<HH", data, 0x2A)
    else:
        raise ValueError("unknown ELF class")
    lowest = None
    for i in range(phnum):
        ph = phoff + i * phentsize
        p_type, = struct.unpack_from("<I", data, ph)
        if ei_class == 2:  # Elf64_Phdr: p_vaddr at 16, p_align at 48
            p_vaddr, = struct.unpack_from("<Q", data, ph + 16)
            p_align, = struct.unpack_from("<Q", data, ph + 48)
        else:  # Elf32_Phdr: p_vaddr at 8, p_align at 28
            p_vaddr, = struct.unpack_from("<I", data, ph + 8)
            p_align, = struct.unpack_from("<I", data, ph + 28)
        if p_type != PT_LOAD:
            continue
        if lowest is None or p_vaddr < lowest[0]:
            lowest = (p_vaddr, p_align or 1)
    if lowest is None:
        return 0
    vaddr, align = lowest
    return vaddr - vaddr % align


def pe_image_base(data):
    """The ImageBase of a PE file (PE32: 4 bytes, PE32+: 8 bytes, in the optional header)."""
    lfanew, = struct.unpack_from("<I", data, 0x3C)
    if data[lfanew:lfanew + 4] != b"PE\0\0":
        raise ValueError("no PE signature")
    opt = lfanew + 24  # after the signature and the 20-byte COFF header
    magic, = struct.unpack_from("<H", data, opt)
    if magic == 0x20B:  # PE32+
        base, = struct.unpack_from("<Q", data, opt + 24)
    elif magic == 0x10B:  # PE32
        base, = struct.unpack_from("<I", data, opt + 28)
    else:
        raise ValueError("unknown optional header magic")
    return base


def macho_text_base(data):
    """The vmaddr of the __TEXT segment of a 64-bit Mach-O file (the default when not found)."""
    ncmds, = struct.unpack_from("<I", data, 16)
    off = 32  # the 64-bit header's size
    for _ in range(ncmds):
        cmd, cmdsize = struct.unpack_from("<II", data, off)
        if cmd == LC_SEGMENT_64 and data[off + 8:off + 14] == b"__TEXT":
            vmaddr, = struct.unpack_from("<Q", data, off + 24)
            return vmaddr
        off += cmdsize
    return MACHO_TEXT_BASE


def lookup_bias(path):
    """Return (format name, the address to add to an offset) for the binary at path."""
    with open(path, "rb") as f:
        head = f.read(64)
        if head[:4] == b"\x7fELF":
            f.seek(0)
            data = f.read(1 << 16)  # the program headers come first
            return "ELF", elf_bias(data)
        if head[:2] == b"MZ":
            lfanew, = struct.unpack_from("<I", head, 0x3C)
            f.seek(0)
            data = f.read(lfanew + 256)
            return "PE", pe_image_base(data)
        if head[:4] == b"\xcf\xfa\xed\xfe":  # 64-bit Mach-O, little endian
            f.seek(0)
            data = f.read(1 << 20)
            return "Mach-O", macho_text_base(data)
    raise ValueError("not an ELF, PE or 64-bit Mach-O file: " + path)


def find_tool():
    for name in ("llvm-addr2line", "addr2line"):
        found = shutil.which(name)
        if found:
            return found
    return None


def frames_of(report):
    """Yield (line, offset or None) for each line; the offset is the razdor+0x value."""
    for line in report.splitlines():
        m = FRAME.search(line)
        yield line, (int(m.group(1), 16) if m else None)


def lookup_addresses(report, bias):
    """The list of addresses to look up, one per razdor+ frame (the first is not a return address)."""
    addresses = []
    first = True
    for _, offset in frames_of(report):
        if offset is None:
            continue
        addresses.append(offset + bias - (0 if first else 1))
        first = False
    return addresses


def run_addr2line(tool, binary, addresses):
    """Map each address to its [(function, file:line), ...] list, innermost first."""
    if not addresses:
        return {}
    args = [tool, "-a", "-f", "-C", "-i", "-e", binary] + ["0x%x" % a for a in addresses]
    out = subprocess.run(args, check=True, capture_output=True, text=True).stdout
    result = {}
    current = None
    pending_func = None
    for line in out.splitlines():
        if line.startswith("0x"):
            current = int(line, 16)
            result.setdefault(current, [])
            pending_func = None
        elif pending_func is None:
            pending_func = line
        else:
            result[current].append((pending_func, line))
            pending_func = None
    return result


def symbolize(binary, report):
    fmt, bias = lookup_bias(binary)
    addresses = lookup_addresses(report, bias)
    tool = find_tool()
    if tool is None:
        print("no llvm-addr2line or addr2line on the PATH: install binutils or llvm; the addresses are:")
        for a in addresses:
            print("  0x%x" % a)
        return 1
    symbols = run_addr2line(tool, binary, addresses)
    print("format %s, bias 0x%x, tool %s" % (fmt, bias, tool), file=sys.stderr)
    index = 0
    for line, offset in frames_of(report):
        print(line)
        if offset is None:
            continue
        address = addresses[index]
        index += 1
        for func, loc in symbols.get(address, [("??", "??:0")]):
            print("    %s at %s" % (func, loc))
    return 0


def main(argv):
    if len(argv) not in (2, 3):
        print("usage: symbolize.py <binary> [report.txt]", file=sys.stderr)
        return 2
    binary = argv[1]
    if len(argv) == 3:
        with open(argv[2], encoding="utf-8", errors="replace") as f:
            report = f.read()
    else:
        report = sys.stdin.read()
    return symbolize(binary, report)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
