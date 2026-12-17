# tools/crash: symbolize a native crash report

A native crash report (a signal, a Windows exception) lists its frames as offsets from the
module base: `razdor+0x12a1f0`. `symbolize.py` turns each offset into the function and the
source line, using the copy of the binary that the build kept.

```
python3 tools/crash/symbolize.py <binary> [report.txt]
```

The report is the crash's panic text, as the admin panel shows it; without a file name it is
read from stdin.

## Where the binaries come from

The dist scripts (`scripts/dist.sh`, `scripts/dist-android.sh`, `scripts/dist-macos.sh`) copy
each built game binary to `$RAZDOR_SYMBOLS_DIR/<version>/<platform>/`, with the commit id in a
`COMMIT` file beside it:

| Platform | File |
|---|---|
| `linux-x86_64` | `razdor` |
| `windows-x86_64` | `Razdor.exe` |
| `android-arm64-v8a`, `android-armeabi-v7a`, `android-x86_64` | `librazdor.so` (built with `--nostrip`) |
| `macos-aarch64`, `macos-x86_64` | `razdor` (one per architecture) |

Set `RAZDOR_SYMBOLS_DIR` to a folder outside git when you build. The folder is machine-local.

CI's Android build (the `android` job of `release.yml`) sets it and uploads the folder as the
`razdor-android-symbols` artifact of the run, kept 90 days:
`GH_TOKEN=$(gh auth token -u indicozy) gh run download <run id> -R indicozy/razdor -n razdor-android-symbols`.
Match the report's version and platform to pick the copy.

## What the tool does

- ELF (Linux, Android): the offset plus the lowest load segment's address, rounded down to its
  alignment (0 for a PIE).
- PE (Windows): the offset plus the ImageBase.
- Mach-O (macOS): the offset plus the `__TEXT` segment's address (`0x100000000` for an executable).
- Every frame after the first is a return address, so 1 is subtracted before the lookup. The
  first frame under `frames:` is the faulting one and is looked up as is.
- An `instruction: 0x… razdor+0x…` line is the faulting instruction: looked up as is, and it is
  not counted as the first frame.
- Entries under `stack scan:` are return addresses: 1 is subtracted from each.
- A copy with no line information (the Windows exe, which has only its symbol table) makes
  addr2line print `??`. For those addresses the function is the nearest text symbol before the
  address, from `llvm-nm` or `nm -n -C`, printed as `name+0xoff`. If neither tool is there, or
  it fails, the line stays `??`.
- One `llvm-addr2line` (or `addr2line`) call with `-f -C -i` looks up all addresses.

If neither tool is on the PATH, the script prints the computed addresses and says which tool is
missing.

## Example

```
$ python3 tools/crash/symbolize.py "$RAZDOR_SYMBOLS_DIR/1.6.2/linux-x86_64/razdor" report.txt
native crash: SIGSEGV
fault address: 0x0000000000000010
module base: 0x0000000000000000
frames:
0x0000000001c0380 razdor+0x11c0380
    razdor::rules::game::Game::promote at ??:?
0x00000000000c7c0f1 razdor+0xc7c0f1
    main at ??:?
```

`??:?` means the copy has no line information (a build without debug info); the function names
still resolve.

The tests (standard library only): `python3 -I -m unittest discover -s tools/crash -p 'test_*.py'`.
