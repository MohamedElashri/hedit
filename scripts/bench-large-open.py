"""Measure Linux editor startup and subsequent CLI opens using synthetic UTF-8 files.

Each editor gets its own virtual display, clipboard, D-Bus session and home.
Time includes the launcher and a real keyboard selection/copy round trip.
"""
import argparse
import json
import os
from pathlib import Path
import runpy
import statistics
import subprocess as sp
import sys
import tempfile
import time


def fixture(root, size, index, long_lines=False):
    path = root / f"sample-{size}-{index}.txt"
    marker = path.stem.encode("ascii")
    block = b"".join(f"{line:08d} ".encode() + b"0123456789abcdef" * 7 + b" ready\n"
                     for line in range(8192))
    if long_lines:
        block = block[:-1].replace(b"\n", b" ") + b"\n"
    with path.open("wb") as stream:
        stream.write(marker + b"\n")
        remaining = size * 1024 * 1024 - stream.tell()
        while remaining:
            remaining -= stream.write(block[:remaining])
    return path


def xdo(*args):
    return sp.run(["xdotool", *args], stdout=sp.PIPE, stderr=sp.DEVNULL,
                  timeout=3).stdout.strip()


def copy_first_line(expected, deadline, stats=None):
    attempts = 0
    while time.monotonic() < deadline:
        attempts += 1
        xdo("key", "--delay", "2", "ctrl+Home", "shift+End", "ctrl+c")
        for _ in range(5):
            time.sleep(0.005)
            try:
                clipboard = sp.run(["xclip", "-selection", "clipboard", "-o"],
                                   capture_output=True, timeout=1)
            except sp.TimeoutExpired:
                continue  # The editor may still be busy opening the next file.
            if clipboard.stdout == expected:
                if stats is not None:
                    stats["edit_copy_retries"] = attempts - 1
                return time.monotonic()
    raise RuntimeError("Editor did not return the expected first line")


def peak_mib(pid):
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    kb = int(next(s for s in status if s.startswith("VmHWM:")).split()[1])
    return round(kb / 1024, 1)


def measure(binary, path, edit):
    marker = path.stem.encode("ascii")
    start = time.monotonic()
    process = sp.Popen([binary, path], stdout=sp.DEVNULL, stderr=sp.DEVNULL)
    deadline = start + 60
    while not (window := xdo("search", "--onlyvisible", "--name", path.stem)):
        if process.poll() not in (0, None):
            raise RuntimeError(f"Launcher exited with {process.returncode}")
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Timed out waiting for {path.name}")
        time.sleep(0.005)
    xdo("windowfocus", window)
    elapsed = copy_first_line(marker, deadline) - start
    pid = int(xdo("getwindowpid", window))
    result = {"ms": round(elapsed * 1000, 1), "peak_mib": peak_mib(pid)}
    if edit:
        start = time.monotonic()
        xdo("key", "x")
        result["edit_ms"] = round((copy_first_line(b"x", start + 20, result) - start) * 1000, 1)
        start = time.monotonic()
        xdo("key", "ctrl+z")
        result["undo_ms"] = round((copy_first_line(marker, start + 20) - start) * 1000, 1)
        with path.open("rb") as stream:
            if stream.readline().rstrip() != marker:
                raise RuntimeError("Editor modified the source file")
    return pid, result


def trace_typing(path, trace_path, pid):
    # The short marker is selected. Optionally type inside the following record.
    inside = "INSIDE_RECORD" in os.environ
    if inside:
        xdo("key", "--delay", "80", "ctrl+Home", "Down", "Home")
        time.sleep(0.3)
    interval = int(os.environ.get("TYPING_INTERVAL_MS", "100")) / 1000
    for _ in range(24):
        xdo("key", "x")
        time.sleep(interval)
    typing_peak_mib = peak_mib(pid)
    if inside:
        xdo("key", "--delay", "60", "shift+Home", "ctrl+c")
        clipboard = sp.run(["xclip", "-selection", "clipboard", "-o"],
                           capture_output=True, timeout=5, check=True)
        if clipboard.stdout != b"x" * 24:
            raise RuntimeError("The record did not receive all typed characters")
        copy_first_line(path.stem.encode("ascii"), time.monotonic() + 10)
    else:
        copy_first_line(b"x" * 24, time.monotonic() + 10)
    xdo("key", "ctrl+q")
    deadline = time.monotonic() + 30
    while xdo("search", "--onlyvisible", "--name", path.stem):
        if time.monotonic() > deadline:
            raise RuntimeError("Timed out waiting for the editor to quit")
        time.sleep(0.1)
    trace = runpy.run_path(str(Path(__file__).with_name("summarize-native-trace.py")))
    samples = trace["read_samples"](Path(trace_path))
    summary = trace["summarize"](samples)
    if summary["dropped_samples"] or sum(s["text_events"] for s in samples) != 24:
        raise RuntimeError("Incomplete native typing trace")
    cpu = summary["groups"]["typing"]["cpu_input_batch_to_paint"]
    return dict(typing_peak_mib=typing_peak_mib, typing_frames=cpu["n"],
                typing_p50_ms=cpu["p50_ms"], typing_p95_ms=cpu["p95_ms"])


def enable_atspi():
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi

    sp.run(["gdbus", "call", "--session", "--dest", "org.a11y.Bus",
            "--object-path", "/org/a11y/bus", "--method",
            "org.freedesktop.DBus.Properties.Set", "org.a11y.Status",
            "IsEnabled", "<true>"], check=True, timeout=5)
    Atspi.init()
    desktop = Atspi.get_desktop(0)
    if desktop is None:
        raise RuntimeError("AT-SPI did not provide a desktop")
    return desktop


def accessible_chars(desktop, path):
    from gi.repository import Atspi

    def focused(node):
        if node.get_state_set().contains(Atspi.StateType.FOCUSED):
            return node
        for i in range(node.get_child_count()):
            child = node.get_child_at_index(i)
            if child and (found := focused(child)):
                return found

    editor = focused(desktop)
    if not editor or editor.get_name() != path.name:
        raise RuntimeError(f"AT-SPI did not find focus on {path.name}")
    count = Atspi.Text.get_character_count(editor)
    # Fixtures are ASCII. Read only the loaded page of a large file.
    with path.open("rb") as stream:
        if path.stat().st_size <= 2 * 1024**2:
            expected = stream.read()
        else:
            expected = stream.read(256 * 1024)
            # Only the 128-byte records end near the page boundary.
            if b"\n" in expected[-128:]:
                expected = expected[:expected.rindex(b"\n") + 1]
    if count != len(expected):
        raise RuntimeError(f"AT-SPI exposed {count} characters, expected {len(expected)}")
    if Atspi.Text.get_text(editor, 0, count) != expected.decode("ascii"):
        raise RuntimeError("AT-SPI text differs from the fixture")
    return count


def trial(binary, paths):
    # Launched only inside xvfb-run. Each path and marker is unique.
    desktop = enable_atspi() if "VERIFY_ATSPI" in os.environ else None
    first_pid = None
    for path in paths:
        pid, result = measure(binary, path, "VERIFY_EDIT" in os.environ)
        if first_pid is not None and pid != first_pid:
            raise RuntimeError("The second file launched a different editor process")
        first_pid = pid
        time.sleep(0.5)
        if desktop is not None:
            result["accessible_chars"] = accessible_chars(desktop, path)
        if trace_path := os.environ.get("HEDIT_NATIVE_TRACE_FILE"):
            result.update(trace_typing(path, trace_path, pid))
        print("RESULT", json.dumps(result), flush=True)
    if "HEDIT_NATIVE_TRACE_FILE" not in os.environ:
        xdo("key", "ctrl+q")
        time.sleep(0.3)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--editor", type=Path, action="append", required=True)
    parser.add_argument("--sizes", type=int, nargs="+", default=[100, 1024])
    parser.add_argument("--iterations", type=int, default=3)
    parser.add_argument("--launch-only", action="store_true",
                        help="Measure only the first file for single-document prototypes.")
    parser.add_argument("--verify-edit", action="store_true",
                        help="Also replace and undo the first line in each temporary file.")
    parser.add_argument("--long-lines", action="store_true",
                        help="Use 1 MiB records after the first-line marker.")
    parser.add_argument("--trace-typing", action="store_true",
                        help="Measure hedit CPU time to paint 24 text inputs on launch.")
    parser.add_argument("--typing-interval-ms", type=int,
                        help="Wait between traced keystrokes (default 100 ms).")
    parser.add_argument("--atspi", action="store_true",
                        help="Enable Linux accessibility and verify the focused editor text.")
    parser.add_argument("--inside-record", action="store_true",
                        help="Trace typing inside the first record after the marker.")
    args = parser.parse_args()
    if args.inside_record and not args.trace_typing:
        parser.error("--inside-record requires --trace-typing")
    if args.trace_typing and (args.verify_edit or not args.launch_only):
        parser.error("--trace-typing requires --launch-only without --verify-edit")
    if args.typing_interval_ms is not None and (
        not args.trace_typing or not 1 <= args.typing_interval_ms <= 2000
    ):
        parser.error("--typing-interval-ms requires --trace-typing and 1-2000 ms")
    if not 1 <= args.iterations <= 20 or not all(1 <= n <= 4096 for n in args.sizes):
        parser.error("Use 1-20 iterations and 1-4096 MiB per file.")
    os.umask(0o077)
    for size in args.sizes:
        results = {binary.resolve(strict=True): [] for binary in args.editor}
        modes = ("launch",) if args.launch_only else ("launch", "running")
        with tempfile.TemporaryDirectory(dir="/tmp") as work:
            paths = [fixture(Path(work), size, i, args.long_lines) for i in range(len(modes))]
            for iteration in range(args.iterations):
                for binary in list(results)[::1 if iteration % 2 == 0 else -1]:
                    home = Path(tempfile.mkdtemp(dir=work))
                    env = {"HOME": str(home), "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8",
                           "XDG_RUNTIME_DIR": str(home)}
                    if args.verify_edit:
                        env["VERIFY_EDIT"] = "1"
                    if args.atspi:
                        env["VERIFY_ATSPI"] = "1"
                    if args.trace_typing:
                        env["HEDIT_NATIVE_TRACE_FILE"] = str(home / "trace.jsonl")
                        if args.typing_interval_ms is not None:
                            env["TYPING_INTERVAL_MS"] = str(args.typing_interval_ms)
                    if args.inside_record:
                        env["INSIDE_RECORD"] = "1"
                    for name in ("config", "cache", "data", "state"):
                        env[f"XDG_{name.upper()}_HOME"] = str(home / name)
                    proc = sp.run(["xvfb-run", "-a", "dbus-run-session", "--", sys.executable,
                                   "-c", "import runpy,sys,pathlib; runpy.run_path(sys.argv[1])"
                                   "['trial'](sys.argv[2], list(map(pathlib.Path, sys.argv[3:])))",
                                   Path(__file__).resolve(), binary, *paths],
                                  env=env, capture_output=True, text=True, timeout=220)
                    if proc.returncode:
                        reason = (proc.stdout + proc.stderr).split("Traceback")[-1]
                        raise SystemExit(f"{binary.name} {size} MiB trial exited {proc.returncode}\n{reason[-800:]}")
                    samples = [json.loads(row[7:]) for row in proc.stdout.splitlines()
                               if row.startswith("RESULT ")]
                    if len(samples) != len(modes):
                        raise SystemExit("Missing editor measurements")
                    results[binary].append(samples)
                    print(binary.name, size, "MiB", dict(zip(modes, samples)), flush=True)
        for binary, samples in results.items():
            for n, mode in enumerate(modes):
                print(binary, size, mode, "median", {
                    key: statistics.median(row[n][key] for row in samples)
                    for key in samples[0][n]}, flush=True)


if __name__ == "__main__":
    main()
