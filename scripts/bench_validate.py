#!/usr/bin/env python3
"""Latency of the offline validator against the diagnostics it replaces.

Usage: bench_validate.py <baseline binary> <new binary> <workspace dir> <target file>

The target file is a path inside the workspace, absolute or relative to it. Release builds only; see
docs/validation/EVAL.md.
"""

import json
import math
import pathlib
import queue
import statistics
import subprocess
import sys
import threading
import time

WARM_CALLS = 50
COLD_RUNS = 5
TIMEOUT = 120  # seconds for one response or one process
SNIPPET = "data work.snippet;\n  set sashelp.class;\n" + "".join(
    f"  x{i} = age * {i};\n" for i in range(1, 47)
) + "run;\n\n"


class Unavailable(Exception):
    """The binary does not offer what is measured."""


class Mcp:
    def __init__(self, binary, root):
        self.process = subprocess.Popen(
            [binary, "--mcp", "--root", root],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.next_id = 0
        self.request(
            "initialize",
            {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}},
        )
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _read(self):
        for line in self.process.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def send(self, message):
        self.process.stdin.write(json.dumps(message).encode() + b"\n")
        self.process.stdin.flush()

    def request(self, method, params):
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        while True:
            line = self.lines.get(timeout=TIMEOUT)
            if line is None:
                raise Unavailable("the server closed its output")
            response = json.loads(line)
            if response.get("id") == self.next_id:
                return response

    def call(self, tool, arguments):
        response = self.request("tools/call", {"name": tool, "arguments": arguments})
        error = response.get("error")
        result = response.get("result", {})
        if error or result.get("isError"):
            raise Unavailable(error["message"] if error else result["content"][0]["text"])

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=TIMEOUT)
        finally:
            self.process.kill()


def percentile(times, percent):
    """Nearest rank."""
    ordered = sorted(times)
    return ordered[max(0, math.ceil(percent / 100 * len(ordered)) - 1)]


def timed(action):
    start = time.perf_counter()
    action()
    return (time.perf_counter() - start) * 1000


def warm(binary, root, tool, arguments):
    server = Mcp(binary, root)
    try:
        server.call(tool, arguments)  # warm-up
        return [timed(lambda: server.call(tool, arguments)) for _ in range(WARM_CALLS)]
    finally:
        server.close()


def cold_mcp(binary, root, tool, arguments):
    """From process start to the first result."""

    def run():
        server = Mcp(binary, root)
        try:
            server.call(tool, arguments)
        finally:
            server.close()

    return [timed(run) for _ in range(COLD_RUNS)]


def process_times(command, accepted):
    def run():
        done = subprocess.run(command, capture_output=True, timeout=TIMEOUT)
        if done.returncode not in accepted:
            message = done.stderr.decode(errors="replace").strip().splitlines()
            raise Unavailable(f"exit code {done.returncode}: {message[0] if message else ''}")

    return [timed(run) for _ in range(COLD_RUNS)]


def measure(label, action):
    """Prints one row and returns the median in milliseconds, or None when it cannot be measured."""
    try:
        times = action()
    except (Unavailable, OSError, ValueError, queue.Empty, subprocess.TimeoutExpired) as error:
        print(f"{label:<46} not available ({str(error) or type(error).__name__})")
        return None
    median = statistics.median(times)
    print(f"{label:<46} median {median:9.2f} ms   p95 {percentile(times, 95):9.2f} ms   n={len(times)}")
    return median


def speedup(label, baseline, new):
    print(f"{label:<46} {f'{baseline / new:.1f}x' if baseline and new else 'n/a'}")


def main(arguments):
    if len(arguments) != 4:
        print(__doc__, file=sys.stderr)
        return 2
    baseline, new = (str(pathlib.Path(a).resolve()) for a in arguments[:2])
    root = pathlib.Path(arguments[2]).resolve()
    target = (root / arguments[3]).resolve()
    if not target.is_file() or root not in target.parents:
        print(f"{target} is not a file inside {root}", file=sys.stderr)
        return 2
    root, file = str(root), target.relative_to(root).as_posix()
    print(f"workspace {root}\ntarget    {file}\n")

    by_file = {"file": file}
    by_code = {"code": SNIPPET, "context_file": file}
    floor = measure("--version spawn, new binary (floor)", lambda: process_times([new, "--version"], (0,)))
    old_warm = measure("baseline sas_diagnostics, warm", lambda: warm(baseline, root, "sas_diagnostics", by_file))
    old_cold = measure("baseline sas_diagnostics, cold process", lambda: cold_mcp(baseline, root, "sas_diagnostics", by_file))
    new_warm = measure("new validate_sas file, warm", lambda: warm(new, root, "validate_sas", by_file))
    code_warm = measure("new validate_sas 50-line code, warm", lambda: warm(new, root, "validate_sas", by_code))
    new_cold = measure(
        "new check <file>, cold process",
        lambda: process_times([new, "check", "--root", root, str(target)], (0, 1)),
    )

    print("\nspeedup of the medians, baseline / new")
    speedup("warm: validate_sas file", old_warm, new_warm)
    speedup("warm: validate_sas code", old_warm, code_warm)
    speedup("cold: check against cold sas_diagnostics", old_cold, new_cold)
    if floor:
        print(f"{'process start is this share of the cold check':<46} {f'{floor / new_cold:.0%}' if new_cold else 'n/a'}")
    return 0


if __name__ == "__main__":
    assert SNIPPET.count("\n") == 50 and percentile([3, 1, 2], 50) == 2 and percentile([1, 2], 95) == 2
    sys.exit(main(sys.argv[1:]))
