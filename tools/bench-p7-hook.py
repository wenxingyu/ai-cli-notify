"""Measure real Codex Stop subprocesses with an isolated profile and HTTP receiver."""

import argparse
from contextlib import contextmanager
import ctypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
from queue import Empty, Queue
import subprocess
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]
STOP = json.loads((ROOT / "tests/fixtures/p2/codex.json").read_text(encoding="utf8"))[-1]


def stats(samples):
    ordered = sorted(samples)
    count = len(ordered)
    return {"n": count, **{
        key: ordered[(percent * count + 99) // 100 - 1]
        for key, percent in [("p50", 50), ("p95", 95), ("p99", 99), ("max", 100)]
    }}


def peak_working_set(process):
    if os.name != "nt":
        return None

    class Memory(ctypes.Structure):
        _fields_ = [("size", ctypes.c_uint32), ("faults", ctypes.c_uint32)] + [
            (name, ctypes.c_size_t) for name in
            ("peak", "working", "peak_paged", "paged", "peak_nonpaged", "nonpaged",
             "pagefile", "peak_pagefile")
        ]

    info = Memory()
    info.size = ctypes.sizeof(info)
    get_memory = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    get_memory.argtypes = [ctypes.c_void_p, ctypes.POINTER(Memory), ctypes.c_uint32]
    if not get_memory(int(process._handle), ctypes.byref(info), info.size):
        raise ctypes.WinError(ctypes.get_last_error())
    return info.peak


@contextmanager
def receiver():
    messages = Queue()

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            at = time.perf_counter_ns()
            self.send_response(200)
            self.send_header("Content-Length", "2")
            self.end_headers()
            self.wfile.write(b"{}")
            messages.put((at, body.decode("utf8")))

        def log_message(self, *_args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/notify", messages
        finally:
            server.shutdown()
            thread.join()


class Profile:
    def __init__(self, binary, root, url):
        self.binary = binary
        self.root = root
        self.env = {k: v for k, v in os.environ.items() if k.upper() in {
            "PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "TEMP", "TMP", "TMPDIR", "LANG"
        }}
        self.env.update(HOME=str(root), USERPROFILE=str(root), APPDATA=str(root),
                        AI_CLI_COMPLETE_NOTIFY_DATA_DIR=str(root),
                        AI_CLI_COMPLETE_NOTIFY_ENV_PATH=str(root / "empty.env"))
        (root / "empty.env").touch()
        channels = {name: {"enabled": False} for name in
                    ["webhook", "feishu", "desktop", "sound", "email", "telegram", "gotify"]}
        channels["webhook"] = {"enabled": True, "urls": [url]}
        (root / "settings.json").write_text(
            json.dumps({"version": 2, "channels": channels, "summary": {"enabled": False}}),
            encoding="utf8",
        )

    def run(self, *args, data=None, expected_stderr=b""):
        began = time.perf_counter_ns()
        with subprocess.Popen([self.binary, *args], cwd=self.root, env=self.env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE) as process:
            try:
                stdout, stderr = process.communicate(data, timeout=15)
            except subprocess.TimeoutExpired:
                process.kill()
                process.communicate()
                raise
            elapsed = time.perf_counter_ns() - began
            if process.returncode or stderr.strip() != expected_stderr:
                raise RuntimeError((args, process.returncode, stderr.decode(errors="replace")))
            return json.loads(stdout), began, elapsed, peak_working_set(process)

    def stop(self, sequence, messages, daemon=False):
        marker = f"p7-benchmark-completion-{sequence:06d}"
        data = json.dumps({**STOP, "cwd": str(self.root), "session_id": marker,
                           "turn_id": marker, "last_assistant_message": marker}).encode()
        reply, began, elapsed, peak = self.run(
            "notify", "--source", "codex", "--from-hook", data=data,
            expected_stderr=b"" if daemon else b"OK webhook",
        )
        if reply != {}:
            raise RuntimeError(f"Unexpected Hook stdout: {reply}")
        received, body = messages.get(timeout=15)
        if marker not in body:
            raise RuntimeError(f"Missing or duplicated completion: {marker}")
        return {"process_ns": elapsed, "to_mock_receiver_ns": received - began,
                "peak_working_set_bytes": peak}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--cold-samples", type=int, default=20)
    parser.add_argument("--warmup", type=int, default=10)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.samples < 1 or args.cold_samples < 1 or args.warmup < 0:
        parser.error("require positive cold/warm samples and nonnegative warmup")

    binary = args.binary.resolve(strict=True)
    cases = {}
    with receiver() as (url, messages):
        cases["standalone_new_profile"] = []
        for sequence in range(args.cold_samples):
            with tempfile.TemporaryDirectory(prefix="notify-cold-") as root:
                profile = Profile(binary, Path(root), url)
                cases["standalone_new_profile"].append(profile.stop(sequence, messages))

        for daemon in [False, True]:
            case = "daemon_warm" if daemon else "standalone_warm"
            with tempfile.TemporaryDirectory(prefix="notify-warm-") as root:
                profile = Profile(binary, Path(root), url)
                try:
                    if daemon and not profile.run("daemon", "start")[0]["running"]:
                        raise RuntimeError("Daemon did not start")
                    records = [profile.stop(sequence, messages, daemon)
                               for sequence in range(args.warmup + args.samples)]
                    cases[case] = records[args.warmup:]
                finally:
                    if daemon:
                        profile.run("daemon", "stop")
        try:
            extra = messages.get(timeout=0.5)
        except Empty:
            pass
        else:
            raise RuntimeError(f"Unexpected duplicate delivery: {extra}")

    summaries = {}
    for case, records in cases.items():
        summaries[case] = {}
        for key in records[0]:
            samples = [record[key] for record in records if record[key] is not None]
            summaries[case][key] = stats(samples) if samples else None
    args.output.write_text(json.dumps({
        "os": platform.platform(), "warmup": args.warmup,
        "summary": summaries, "samples": cases,
    }, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
