"""Run Release process benchmarks without changing the host's caches."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument("binary", type=Path)
parser.add_argument("--samples", type=int, default=100)
parser.add_argument("--warmup", type=int, default=20)
parser.add_argument("--output", type=Path)
args = parser.parse_args()
binary = args.binary.resolve()
if args.samples < 1 or args.warmup < 0:
    parser.error("sample count must be positive and warmup nonnegative")

if os.name == "nt":
    class MemoryCounters(ctypes.Structure):
        _fields_ = [("size", ctypes.c_uint32), ("faults", ctypes.c_uint32)] + [
            (name, ctypes.c_size_t) for name in ("peak", "working", "peak_paged", "paged",
                                                "peak_nonpaged", "nonpaged", "pagefile", "peak_pagefile")
        ]

    get_memory = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    get_memory.argtypes = [ctypes.c_void_p, ctypes.POINTER(MemoryCounters), ctypes.c_uint32]
    get_memory.restype = ctypes.c_int


def rss(process):
    if os.name != "nt":
        return None
    info = MemoryCounters()
    info.size = ctypes.sizeof(info)
    if not get_memory(int(process._handle), ctypes.byref(info), info.size):
        return None
    return info.peak


def stats(values):
    data = sorted(values)
    if not data:
        return None
    def percentile(percent):
        return data[(percent * len(data) + 99) // 100 - 1]

    return dict(n=len(data), min=data[0], p50=percentile(50), p95=percentile(95),
                p99=percentile(99), max=data[-1])


def sample(workload, directory):
    root = Path(directory)
    keys = {"path", "systemroot", "systemdrive", "comspec", "windir", "pathext",
            "temp", "tmp", "ld_library_path", "lang"}
    env = {k: v for k, v in os.environ.items() if k.lower() in keys}
    env.update(HOME=str(root), USERPROFILE=str(root), APPDATA=str(root),
               AI_CLI_COMPLETE_NOTIFY_DATA_DIR=str(root),
               AI_CLI_COMPLETE_NOTIFY_ENV_PATH=str(root / "empty.env"))
    start = time.perf_counter_ns()
    with subprocess.Popen([str(binary), *workload], cwd=root, env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        out, err = proc.communicate(timeout=15)
        duration = time.perf_counter_ns() - start
        assert proc.returncode == 0 and not err, (workload, proc.returncode, err[:200])
        peak = rss(proc)
    if workload[0] != "help":
        data = json.loads(out)
        if workload[0] == "paths":
            assert Path(data["dataDir"]) == root
        elif workload[0] == "config":
            assert data["version"] == 2
        else:
            assert "threshold" in data["reason"]
    else:
        assert b"summary-test" in out
    return {"elapsed_ns": duration, "peak_working_set_bytes": peak}


def configure(root):
    (Path(root) / "settings.json").write_text(
        '{"version":2,"sources":{"claude":{"minDurationMinutes":1}}}', encoding="utf-8")


work = {
    "help": ["help"], "paths": ["paths"], "config": ["config"],
    "notify_filtered": ["notify", "--json", "--duration-ms", "12"],
}
payload = {"os": platform.platform(), "binary_size_bytes": binary.stat().st_size,
           "cold_definition": "new process and settings root, OS cache uncontrolled",
           "warm_definition": "new process, reused settings root after warmup",
           "warmup_per_case": args.warmup, "cases": {}}
for name, workload in work.items():
    cold = []
    for _ in range(args.samples):
        with tempfile.TemporaryDirectory(prefix="notify-p1-cold-") as root:
            if name == "notify_filtered":
                configure(root)
            cold.append(sample(workload, root))
    with tempfile.TemporaryDirectory(prefix="notify-p1-warm-") as root:
        if name == "notify_filtered":
            configure(root)
        for _ in range(args.warmup):
            sample(workload, root)
        warm = [sample(workload, root) for _ in range(args.samples)]
    payload["cases"][name] = {
        mode: {"elapsed_ns": stats([row["elapsed_ns"] for row in records]),
               "peak_working_set_bytes": stats([row["peak_working_set_bytes"] for row in records
                                                if row["peak_working_set_bytes"] is not None]),
               "samples": records}
        for mode, records in (("new_profile", cold), ("warm_profile", warm))
    }
if args.output:
    args.output.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
else:
    print(json.dumps(payload, indent=2))
