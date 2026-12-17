"""Unit tests for symbolize.py's pure parts: the frame parsing and the base of each binary format.

Run from the repository root:
    python3 -I -m unittest discover -s tools/crash -p 'test_*.py'
"""

import contextlib
import io
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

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


class ReturnAddressRules(unittest.TestCase):
    def test_instruction_line_is_looked_up_as_is_and_is_not_the_first_frame(self):
        report = "instruction: 0x1 razdor+0x100\nframes:\n0x2 razdor+0x200\n0x3 razdor+0x300\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0), [0x100, 0x200, 0x2FF])

    def test_instruction_line_gets_the_bias(self):
        self.assertEqual(symbolize.lookup_addresses("instruction: 0x1 razdor+0x10\n", 0x400000), [0x400010])

    def test_stack_scan_entries_are_return_addresses(self):
        report = "frames:\n0x1 razdor+0x100\nstack scan:\n0x2 razdor+0x200\n0x3 razdor+0x300\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0), [0x100, 0x1FF, 0x2FF])

    def test_stack_scan_before_frames_does_not_take_the_first_frame(self):
        report = "stack scan:\n0x2 razdor+0x200\nframes:\n0x1 razdor+0x100\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0), [0x1FF, 0x100])

    def test_stack_scan_entries_are_not_counted_as_frames(self):
        report = "stack scan:\n0x2 razdor+0x200\nframes:\n0x1 razdor+0x100\n0x3 razdor+0x300\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0), [0x1FF, 0x100, 0x2FF])

    def test_headerless_lines_follow_the_first_frame_rule(self):
        report = "0x1 razdor+0x100\n0x2 razdor+0x200\n"
        self.assertEqual(symbolize.lookup_addresses(report, 0), [0x100, 0x1FF])

    def test_frames_of_reports_the_offset_of_each_line(self):
        report = "instruction: 0x1 razdor+0x100\nfault address: 0x0\nframes:\n0x2 razdor+0x200\n"
        self.assertEqual(list(symbolize.frames_of(report)), [
            ("instruction: 0x1 razdor+0x100", 0x100),
            ("fault address: 0x0", None),
            ("frames:", None),
            ("0x2 razdor+0x200", 0x200),
        ])


class NearestName(unittest.TestCase):
    table = ([0x100, 0x200, 0x300], ["alpha", "beta", "gamma"])

    def test_exact_address_is_offset_zero(self):
        self.assertEqual(symbolize.nearest_name(self.table, 0x200), "beta+0x0")

    def test_address_between_symbols_uses_the_preceding_one(self):
        self.assertEqual(symbolize.nearest_name(self.table, 0x2F0), "beta+0xf0")

    def test_address_past_the_last_symbol_uses_the_last_one(self):
        self.assertEqual(symbolize.nearest_name(self.table, 0x500), "gamma+0x200")

    def test_address_before_the_first_symbol_has_no_name(self):
        self.assertIsNone(symbolize.nearest_name(self.table, 0xFF))

    def test_empty_table_has_no_name(self):
        self.assertIsNone(symbolize.nearest_name(([], []), 0x100))


class NmSymbols(unittest.TestCase):
    OUTPUT = (
        "0000000000000200 T beta\n"
        "0000000000000100 t alpha\n"
        "0000000000000300 D data\n"
        "0000000000000150 U ext\n"
        "0000000000000400 W weak name(with space)\n"
        "not a symbol line\n"
    )

    def run_with(self, tools, output=OUTPUT, run_side_effect=None):
        def which(name):
            return tools.get(name)
        run = mock.Mock(return_value=subprocess.CompletedProcess([], 0, stdout=output))
        if run_side_effect is not None:
            run.side_effect = run_side_effect
        with mock.patch.object(symbolize.shutil, "which", side_effect=which), \
                mock.patch.object(symbolize.subprocess, "run", run):
            return symbolize.load_symbols("/bin/razdor.exe"), run

    def test_text_symbols_sorted_by_address(self):
        (addrs, names), run = self.run_with({"llvm-nm": "/x/llvm-nm", "nm": "/x/nm"})
        self.assertEqual(addrs, [0x100, 0x200, 0x400])
        self.assertEqual(names, ["alpha", "beta", "weak name(with space)"])
        self.assertEqual(run.call_args[0][0], ["/x/llvm-nm", "-n", "-C", "/bin/razdor.exe"])

    def test_nm_is_used_when_llvm_nm_is_missing(self):
        (addrs, names), run = self.run_with({"nm": "/x/nm"})
        self.assertEqual(addrs, [0x100, 0x200, 0x400])
        self.assertEqual(run.call_args[0][0], ["/x/nm", "-n", "-C", "/bin/razdor.exe"])

    def test_no_tool_gives_no_symbols_and_runs_nothing(self):
        (addrs, names), run = self.run_with({})
        self.assertEqual((addrs, names), ([], []))
        run.assert_not_called()

    def test_failing_tool_gives_no_symbols(self):
        err = subprocess.CalledProcessError(1, "nm")
        (addrs, names), _ = self.run_with({"nm": "/x/nm"}, run_side_effect=err)
        self.assertEqual((addrs, names), ([], []))


class FallbackInSymbolize(unittest.TestCase):
    REPORT = "frames:\n0x1 razdor+0x100\n0x2 razdor+0x200\n"

    def run_symbolize(self, table, nm_tool_for_fallback=True):
        # PE bias 0x400000: the first frame is 0x400100 (as is), the second 0x4001FF (return address).
        lines = {0x400100: [("??", "??:0")], 0x4001FF: [("known_fn", "f.c:1")]}
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(symbolize, "lookup_bias", return_value=("PE", 0x400000)), \
                mock.patch.object(symbolize, "find_tool", return_value="/x/addr2line"), \
                mock.patch.object(symbolize, "run_addr2line", return_value=lines), \
                mock.patch.object(symbolize, "load_symbols", return_value=table) as load, \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = symbolize.symbolize("/bin/razdor.exe", self.REPORT)
        return code, out.getvalue().splitlines(), load

    def test_unknown_address_gets_the_nearest_nm_symbol(self):
        code, lines, load = self.run_symbolize(([0x400000, 0x400080], ["start", "inner"]))
        self.assertEqual(code, 0)
        self.assertIn("    inner+0x80 at ??:0", lines)
        self.assertIn("    known_fn at f.c:1", lines)
        load.assert_called_once_with("/bin/razdor.exe")

    def test_nm_is_not_run_when_every_address_is_known(self):
        lines = {0x400100: [("known", "f.c:2")], 0x4001FF: [("known_fn", "f.c:1")]}
        out = io.StringIO()
        with mock.patch.object(symbolize, "lookup_bias", return_value=("PE", 0x400000)), \
                mock.patch.object(symbolize, "find_tool", return_value="/x/addr2line"), \
                mock.patch.object(symbolize, "run_addr2line", return_value=lines), \
                mock.patch.object(symbolize, "load_symbols") as load, \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            symbolize.symbolize("/bin/razdor.exe", self.REPORT)
        load.assert_not_called()

    def test_question_marks_stay_when_nm_has_no_symbols(self):
        code, lines, _ = self.run_symbolize(([], []))
        self.assertIn("    ?? at ??:0", lines)
        self.assertIn("    known_fn at f.c:1", lines)


if __name__ == "__main__":
    unittest.main()
