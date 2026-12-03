"""Measure idle CPU, working set and memory after a verified Codex Watch burst."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import time


def process_sample(process):
    if os.name == "nt":
        class Memory(ctypes.Structure):
            _fields_ = [("size", ctypes.c_uint32), ("faults", ctypes.c_uint32)] + [
                (field, ctypes.c_size_t) for field in (
                    "peak", "working", "peak_paged", "paged", "peak_nonpaged",
                    "nonpaged", "pagefile", "peak_pagefile",
                )
            ]

        handle = ctypes.c_void_p(int(process._handle))
        times = [ctypes.c_uint64() for _ in range(4)]
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        if not kernel.GetProcessTimes(handle, *(ctypes.byref(t) for t in times)):
            raise ctypes.WinError(ctypes.get_last_error())
        memory = Memory()
        memory.size = ctypes.sizeof(memory)
        psapi = ctypes.WinDLL("psapi", use_last_error=True)
        if not psapi.GetProcessMemoryInfo(handle, ctypes.byref(memory), memory.size):
            raise ctypes.WinError(ctypes.get_last_error())
        return (times[2].value + times[3].value) / 1e7, memory.working, memory.peak

    stat = Path(f"/proc/{process.pid}/stat")
    if stat.exists():
        fields = stat.read_text().rsplit(")", 1)[1].split()
        cpu = (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
        status = Path(f"/proc/{process.pid}/status").read_text().splitlines()
        memory = {line.split(":", 1)[0]: int(line.split()[1]) * 1024 for line in status
                  if line.startswith(("VmRSS:", "VmHWM:"))}
        return cpu, memory["VmRSS"], memory.get("VmHWM")

    elapsed, rss = subprocess.check_output(
        ["ps", "-p", str(process.pid), "-o", "time=,rss="], text=True,
    ).split()
    cpu = sum(float(part) * 60**place for place, part in enumerate(reversed(elapsed.split(":"))))
    return cpu, int(rss) * 1024, None


def run_case(command, count, idle_seconds, idle_samples, turns):
    with tempfile.TemporaryDirectory(prefix="ai-notify-p3-") as directory:
        home = Path(directory)
        root = home / ".codex" / "sessions"
        root.mkdir(parents=True)
        data = home / "data"
        data.mkdir()
        (data / "settings.json").write_text(json.dumps({
            "version": 2,
            "channels": {
                name: {"enabled": False} for name in
                ["webhook", "feishu", "desktop", "sound", "email", "telegram", "gotify", "summary"]
            },
        }), encoding="utf8")
        paths = [root / f"{i}.jsonl" for i in range(count)]
        for index, path in enumerate(paths):
            path.write_text(json.dumps({"type": "session_meta", "payload": {
                "id": f"session-{index}", "cwd": str(home), "source": "cli",
            }}) + "\n",
                            encoding="utf8")
        env = {key: value for key, value in os.environ.items()
               if key.upper() in {"PATH", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC",
                                  "PATHEXT", "TEMP", "TMP", "LD_LIBRARY_PATH", "LANG"}}
        env.update(HOME=str(home), USERPROFILE=str(home), APPDATA=str(home),
                   AI_CLI_COMPLETE_NOTIFY_DATA_DIR=str(data),
                   AI_CLI_COMPLETE_NOTIFY_ENV_PATH=str(data / "empty.env"),
                   CODEX_FOLLOW_TOP_N=str(count), CODEX_SEED_CATCHUP_MS="0",
                   CODEX_WATCH_BACKEND="sessions")
        with subprocess.Popen([*command, "watch", "--sources", "codex", "--quiet"],
                              cwd=home, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as process:
            try:
                def lines():
                    return [line for log in data.rglob("*.log")
                            for line in log.read_text(encoding="utf8", errors="replace").splitlines()]

                deadline = time.monotonic() + 15
                while sum("following " in line for line in lines()) < count:
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError(f"{count} sessions failed to attach")
                    time.sleep(0.05)
                began = time.monotonic()
                cpu_before, rss_before, _ = process_sample(process)
                last_wall, last_cpu = began, cpu_before
                idle_windows = []
                for index in range(idle_samples):
                    deadline = began + idle_seconds * (index + 1) / idle_samples
                    time.sleep(max(0, deadline - time.monotonic()))
                    cpu_idle, rss_idle, _ = process_sample(process)
                    current_wall = time.monotonic()
                    idle_windows.append({
                        "wall_seconds": current_wall - last_wall,
                        "one_core_percent": 100 * (cpu_idle - last_cpu) / (current_wall - last_wall),
                        "working_set_bytes": rss_idle,
                    })
                    last_wall, last_cpu = current_wall, cpu_idle
                wall = time.monotonic() - began

                burst_started = time.monotonic()
                at = time.time_ns() // 1_000_000
                for session, path in enumerate(paths):
                    with path.open("a", encoding="utf8") as writer:
                        for turn in range(turns):
                            for kind in ["task_started", "task_complete"]:
                                writer.write(json.dumps({"type": "event_msg", "timestamp": at, "payload": {
                                    "type": kind, "turn_id": f"{session}-{turn}",
                                    "last_agent_message": f"fixture completion {session}-{turn}",
                                }}) + "\n")
                                at += 1
                expected = count * turns
                status = "complete"
                while True:
                    processed = sum(("[watch][codex]" in line and ("skipped:" in line or "sent:" in line))
                                    for line in lines())
                    if processed >= expected:
                        break
                    if process.poll() is not None:
                        raise RuntimeError(f"Watch exited during the {count}-session burst")
                    if time.monotonic() - burst_started > 30:
                        status = "timed_out"
                        break
                    time.sleep(0.025)
                if processed > expected:
                    status = "duplicate_results"
                burst_seconds = time.monotonic() - burst_started
                _, rss_after, peak = process_sample(process)
                return {
                    "sessions": count, "idle_seconds": wall, "idle_cpu_seconds": cpu_idle - cpu_before,
                    "idle_one_core_percent": 100 * (cpu_idle - cpu_before) / wall,
                    "idle_windows": idle_windows,
                    "working_set_before_idle_bytes": rss_before, "working_set_after_idle_bytes": rss_idle,
                    "working_set_after_burst_bytes": rss_after, "peak_working_set_bytes": peak,
                    "burst_expected_turns": expected, "burst_turns": processed,
                    "burst_status": status, "burst_seconds": burst_seconds,
                }
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--upstream", type=Path, help="Isolated upstream ai-reminder.js")
    parser.add_argument("--idle-seconds", type=float, default=10)
    parser.add_argument("--idle-samples", type=int, default=1)
    parser.add_argument("--turns", type=int, default=10)
    parser.add_argument("--sessions", type=int, nargs="+", default=[1, 10, 100])
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if args.idle_seconds <= 0 or args.idle_samples < 1 or args.turns < 1 or any(n < 1 for n in args.sessions):
        parser.error("idle duration, sample, turn and session counts must be positive")
    commands = {"rust": [str(args.binary.resolve())]}
    if args.upstream:
        commands["upstream"] = ["node", str(args.upstream.resolve())]
    report = {"os": platform.platform(), "scenarios": {}}
    for name, command in commands.items():
        report["scenarios"][name] = []
        for count in args.sessions:
            sample = run_case(command, count, args.idle_seconds, args.idle_samples, args.turns)
            report["scenarios"][name].append(sample)
            print(f"{name}: {count} sessions, {sample['burst_turns']}/{sample['burst_expected_turns']} "
                  f"results ({sample['burst_status']})", file=sys.stderr, flush=True)
    contents = json.dumps(report, indent=2) + "\n"
    if args.output:
        args.output.write_text(contents, encoding="utf8")
    else:
        print(contents, end="")
    if any(sample["burst_status"] != "complete" for sample in report["scenarios"]["rust"]):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
