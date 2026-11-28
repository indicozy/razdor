"""Unit tests for symbolize.py's pure parts: the frame parsing and the base of each binary format.

Run from the repository root:
    python3 -I -m unittest discover -s tools/crash -p 'test_*.py'
"""

import os
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import symbolize  # noqa: E402


def elf64(load_segments):
    """A minimal little-endian ELF64 header with PT_LOAD program headers (vaddr, align)."""
    phoff = 64
    data = bytearray(phoff + 56 * len(load_segments))
    data[0:4] = b"\x7fELF"
    data[4] = 2  # ELFCLASS64
    data[5] = 1  # little endian
    struct.pack_into("<Q", data, 0x20, phoff)
    struct.pack_into("<HH", data, 0x36, 56, len(load_segments))
    for i, (vaddr, align) in enumerate(load_segments):
        ph = phoff + 56 * i
        struct.pack_into("<I", data, ph, 1)  # PT_LOAD
        struct.pack_into("<Q", data, ph + 16, vaddr)
        struct.pack_into("<Q", data, ph + 48, align)
    return bytes(data)


def elf32(load_segments):
    """A minimal little-endian ELF32 header with PT_LOAD program headers (vaddr, align)."""
    phoff = 52
    data = bytearray(phoff + 32 * len(load_segments))
    data[0:4] = b"\x7fELF"
    data[4] = 1  # ELFCLASS32
    data[5] = 1
    struct.pack_into("<I", data, 0x1C, phoff)
    struct.pack_into("<HH", data, 0x2A, 32, len(load_segments))
    for i, (vaddr, align) in enumerate(load_segments):
        ph = phoff + 32 * i
        struct.pack_into("<I", data, ph, 1)
        struct.pack_into("<I", data, ph + 8, vaddr)
        struct.pack_into("<I", data, ph + 28, align)
    return bytes(data)


def pe(magic, image_base):
    """A minimal PE header: DOS stub pointer, PE signature, COFF header, optional header magic and ImageBase."""
    lfanew = 0x80
    data = bytearray(lfanew + 24 + 0x40)
    data[0:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, lfanew)
    data[lfanew:lfanew + 4] = b"PE\0\0"
    opt = lfanew + 24
    struct.pack_into("<H", data, opt, magic)
    if magic == 0x20B:
        struct.pack_into("<Q", data, opt + 24, image_base)
    else:
        struct.pack_into("<I", data, opt + 28, image_base)
    return bytes(data)


def macho64(text_vmaddr):
    """A minimal 64-bit little-endian Mach-O header with one LC_SEGMENT_64 for __TEXT."""
    cmdsize = 72
    data = bytearray(32 + cmdsize)
    struct.pack_into("<I", data, 0, 0xFEEDFACF)
    struct.pack_into("<I", data, 16, 1)  # ncmds
    struct.pack_into("<I", data, 20, cmdsize)
    struct.pack_into("<II", data, 32, symbolize.LC_SEGMENT_64, cmdsize)
    data[40:46] = b"__TEXT"
    struct.pack_into("<Q", data, 56, text_vmaddr)
    return bytes(data)


def write_temp(data):
    handle, path = tempfile.mkstemp()
    with os.fdopen(handle, "wb") as f:
        f.write(data)
    return path


class FrameParsing(unittest.TestCase):
    def test_only_razdor_frames_are_looked_up_and_first_is_not_a_return_address(self):
        report = "native crash: SIGSEGV\nframes:\n0x1234 razdor+0x100\n0x7f00 \n0x5678 razdor+0x200\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0), [0x100, 0x1FF])

    def test_bias_is_added_and_applies_to_every_frame(self):
        report = "0xabc razdor+0x10\n0xdef razdor+0x20\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0x400000), [0x400010, 0x40001F])

    def test_hex_is_case_insensitive(self):
        self.assertEqual(symbolize.lookup_addresses("razdor+0xABC\n", 0), [0xABC])


class ElfBase(unittest.TestCase):
    def test_pie_with_first_segment_at_zero_has_no_bias(self):
        self.assertEqual(symbolize.elf_bias(elf64([(0, 0x1000), (0xA2E180, 0x1000)])), 0)

    def test_lowest_segment_rounded_down_to_alignment(self):
        self.assertEqual(symbolize.elf_bias(elf64([(0x401234, 0x1000)])), 0x401000)

    def test_lowest_is_taken_not_the_first_listed(self):
        self.assertEqual(symbolize.elf_bias(elf64([(0x500000, 0x1000), (0x400000, 0x1000)])), 0x400000)

    def test_elf32(self):
        self.assertEqual(symbolize.elf_bias(elf32([(0x8048000, 0x1000)])), 0x8048000)

    def test_lookup_bias_reads_the_file(self):
        path = write_temp(elf64([(0x400000, 0x1000)]))
        try:
            self.assertEqual(symbolize.lookup_bias(path), ("ELF", 0x400000))
        finally:
            os.unlink(path)


class PeBase(unittest.TestCase):
    def test_pe32_plus_reads_eight_byte_image_base(self):
        self.assertEqual(symbolize.pe_image_base(pe(0x20B, 0x140000000)), 0x140000000)

    def test_pe32_reads_four_byte_image_base(self):
        self.assertEqual(symbolize.pe_image_base(pe(0x10B, 0x400000)), 0x400000)

    def test_lookup_bias_reads_the_file(self):
        path = write_temp(pe(0x20B, 0x140000000))
        try:
            self.assertEqual(symbolize.lookup_bias(path), ("PE", 0x140000000))
        finally:
            os.unlink(path)


class MachOBase(unittest.TestCase):
    def test_text_vmaddr_is_read(self):
        self.assertEqual(symbolize.macho_text_base(macho64(0x100000000)), 0x100000000)

    def test_default_when_no_text_segment(self):
        data = bytearray(macho64(0x200000000))
        data[40:46] = b"__DATA"
        self.assertEqual(symbolize.macho_text_base(bytes(data)), symbolize.MACHO_TEXT_BASE)

    def test_lookup_bias_reads_the_file(self):
        path = write_temp(macho64(0x100000000))
        try:
            self.assertEqual(symbolize.lookup_bias(path), ("Mach-O", 0x100000000))
        finally:
            os.unlink(path)


if __name__ == "__main__":
    unittest.main()
