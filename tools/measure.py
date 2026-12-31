#!/usr/bin/env python3
"""Measures launch time, memory and idle CPU of a release build. Read-only on GitHub.

Usage: tools/measure.py [--offline] [--json FILE]     OXEL_HOME picks the cache.
       tools/measure.py --demo [--check]              Ten tabs on testkit's demo GitHub.
       tools/measure.py --large [--check]             Scrolls very long pages of the demo and times their frames.
       tools/measure.py --rounds 100 [--check]        Goes through the ten tabs so often and compares the memory.
Close other busy programs first. --offline runs the app in a sandbox without any network (macOS only).
These three need `cargo build --release -p oxel -p testkit`. --check fails above the limits below.
"""
import argparse, ctypes, json, os, re, sqlite3, subprocess, sys, tempfile, time
from queue import Empty, Queue
from threading import Thread

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = ".exe" if os.name == "nt" else ""
APP = os.path.join(ROOT, "target", "release", f"oxel{EXE}")
DEMO = os.path.join(ROOT, "target", "release", f"demo{EXE}")
PORT = 4790

# The targets are 500 ms, 50 ms, 250 MB and 0.5%. The times leave room for CI's slow, shared Macs,
# and the demo asks for news every second instead of every minute.
LIMITS = {"launch_median_ms": 2000, "tab_median_ms": 200, "memory_mb": 250, "idle_cpu_percent": 5,
          "slowest_median_ms": 34, "large_memory_mb": 700, "grown_mb": 60}

REPO = "acme/rocket"
TABS = [
    {"Pull": {"repo": REPO, "number": 42}},
    {"Pulls": "is:open is:pr author:@me"},
    {"Issues": "is:open is:issue"},
    {"Repo": REPO},
    {"Code": {"repo": REPO, "rev": "", "path": "src/engine.rs"}},
    {"Commits": {"repo": REPO, "rev": "", "path": ""}},
    {"Branches": REPO},
    {"Releases": REPO},
    {"Actions": {"repo": REPO, "workflow": "", "query": ""}},
    {"Blame": {"repo": REPO, "rev": "main", "path": "src/engine.rs"}},
]

LARGE = {
    "56,000 changed lines": {"Pull": {"repo": REPO, "number": 44, "tab": "Files"}},
    "1,000 comments": {"Issue": {"repo": "moonbase/api", "number": 109}},
    "100,000 rows": {"Code": {"repo": REPO, "rev": "main", "path": "samples/flight.csv"}},
    "100,000 log lines": {"Run": {"repo": REPO, "id": 9001, "attempt": None, "job": 5003}},
    "40,000 lines": {"Code": {"repo": REPO, "rev": "main", "path": "samples/flight.log"}},
    "500 pull requests in a month": {"Profile": {"login": "priya-ops", "tab": "Overview"}},
}


def _pump(stream, out):
    try:
        for text in stream:
            out.put(text)
    finally:
        out.put(None)


def _start_reader(proc):
    lines = Queue()
    Thread(target=_pump, args=(proc.stdout, lines), daemon=True).start()
    return lines


def line(app, wait=30):
    """The next line the app prints, or a clear failure instead of hanging."""
    try:
        text = app._lines.get(timeout=wait)
    except Empty:
        text = None
    if not text:
        app.kill()
        sys.exit(f"The app printed nothing for {wait} seconds.")
    return text


def launch(offline=False, **extra):
    env = {**os.environ, "OXEL_READ_ONLY": "1", "OXEL_TIMING": "1", **extra}
    command = [APP]
    if offline:
        if sys.platform != "darwin":
            sys.exit("--offline uses macOS sandbox-exec and is only supported on macOS.")
        command = ["sandbox-exec", "-p", "(version 1)(allow default)(deny network*)", APP]
    app = subprocess.Popen(
        command,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
        errors="replace",
        bufsize=1,
    )
    app._lines = _start_reader(app)
    found = re.search(r"after (\d+) ms with (\d+)", line(app))
    if not found:
        app.kill()
        sys.exit("The app didn't report its first frame.")
    return app, int(found[1]), int(found[2])


def stop(app):
    app.kill()
    app.wait()
    time.sleep(0.5)


if os.name == "nt":
    _PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
    _PROCESS_VM_READ = 0x0010

    class _FILETIME(ctypes.Structure):
        _fields_ = [("dwLowDateTime", ctypes.c_uint32), ("dwHighDateTime", ctypes.c_uint32)]

    class _PROCESS_MEMORY_COUNTERS_EX(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_uint32),
            ("PageFaultCount", ctypes.c_uint32),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
            ("PrivateUsage", ctypes.c_size_t),
        ]

    _kernel32 = ctypes.windll.kernel32
    _kernel32.OpenProcess.argtypes = [ctypes.c_uint32, ctypes.c_int, ctypes.c_uint32]
    _kernel32.OpenProcess.restype = ctypes.c_void_p
    _kernel32.CloseHandle.argtypes = [ctypes.c_void_p]
    _kernel32.CloseHandle.restype = ctypes.c_int
    _kernel32.GetProcessTimes.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
        ctypes.POINTER(_FILETIME),
    ]
    _kernel32.GetProcessTimes.restype = ctypes.c_int
    _kernel32.K32GetProcessMemoryInfo.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(_PROCESS_MEMORY_COUNTERS_EX),
        ctypes.c_uint32,
    ]
    _kernel32.K32GetProcessMemoryInfo.restype = ctypes.c_int

    def _filetime_seconds(ft):
        return ((ft.dwHighDateTime << 32) | ft.dwLowDateTime) / 1e7

    def _win_open_process(pid, access):
        handle = _kernel32.OpenProcess(access, 0, pid)
        if not handle:
            raise OSError(f"OpenProcess failed for pid {pid}")
        return handle


def _parse_linux_stat_cpu(stat_text, clk_tck):
    fields = stat_text.rsplit(")", 1)[1].split()
    utime = int(fields[11])
    stime = int(fields[12])
    return (utime + stime) / clk_tck


def _parse_linux_memory_kb(lines, keys):
    for key in keys:
        for entry in lines:
            if entry.startswith(key):
                return int(entry.split()[1])
    return None


def cpu_seconds(pid):
    if sys.platform == "darwin":
        parts = subprocess.check_output(["ps", "-o", "cputime=", "-p", str(pid)], text=True).strip().split(":")
        total = 0.0
        for part in parts:
            total = total * 60.0 + float(part)
        return total
    if sys.platform.startswith("linux"):
        with open(f"/proc/{pid}/stat", encoding="utf-8") as f:
            return _parse_linux_stat_cpu(f.read(), os.sysconf("SC_CLK_TCK"))
    if os.name == "nt":
        handle = _win_open_process(pid, _PROCESS_QUERY_LIMITED_INFORMATION)
        try:
            creation, exit_t, kernel, user = _FILETIME(), _FILETIME(), _FILETIME(), _FILETIME()
            if not _kernel32.GetProcessTimes(
                handle, ctypes.byref(creation), ctypes.byref(exit_t), ctypes.byref(kernel), ctypes.byref(user)
            ):
                raise OSError(f"GetProcessTimes failed for pid {pid}")
            return _filetime_seconds(kernel) + _filetime_seconds(user)
        finally:
            _kernel32.CloseHandle(handle)
    raise RuntimeError(f"Unsupported platform for CPU measurement: {sys.platform}")


def footprint_mb(pid):
    if sys.platform == "darwin":
        text = subprocess.check_output(["footprint", "-p", str(pid)], text=True, stderr=subprocess.DEVNULL)
        number, unit = re.search(r"Footprint: ([\d.]+) (KB|MB|GB)", text).groups()
        return float(number) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}[unit]
    if sys.platform.startswith("linux"):
        for path, keys in (
            (f"/proc/{pid}/smaps_rollup", ("Pss:", "Rss:")),
            (f"/proc/{pid}/status", ("VmRSS:",)),
        ):
            try:
                with open(path, encoding="utf-8") as f:
                    kb = _parse_linux_memory_kb(f.read().splitlines(), keys)
            except OSError:
                continue
            if kb is not None:
                return kb / 1024.0
        raise RuntimeError(f"Could not read memory usage for pid {pid}")
    if os.name == "nt":
        try:
            handle = _win_open_process(pid, _PROCESS_QUERY_LIMITED_INFORMATION | _PROCESS_VM_READ)
        except OSError:
            handle = _win_open_process(pid, _PROCESS_QUERY_LIMITED_INFORMATION)
        try:
            counters = _PROCESS_MEMORY_COUNTERS_EX()
            counters.cb = ctypes.sizeof(counters)
            if not _kernel32.K32GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb):
                raise OSError(f"K32GetProcessMemoryInfo failed for pid {pid}")
            return counters.WorkingSetSize / (1024 * 1024)
        finally:
            _kernel32.CloseHandle(handle)
    raise RuntimeError(f"Unsupported platform for memory measurement: {sys.platform}")


def idle_cpu(app, seconds):
    start = cpu_seconds(app.pid)
    time.sleep(seconds)
    return round((cpu_seconds(app.pid) - start) / seconds * 100, 2)


def settle(app, limit=60):
    """Waits for the first sync, avatars and preloaded pages: until 5 quiet seconds in a row.
    Something that never stops still shows in the measurement after it."""
    time.sleep(5)
    quiet, end = 0, time.time() + limit
    while quiet < 5 and time.time() < end:
        quiet = quiet + 1 if idle_cpu(app, 1) < 2 else 0


def median(numbers):
    return sorted(numbers)[len(numbers) // 2]


def real(offline):
    times = []
    for _ in range(7):
        app, ms, threads = launch(offline)
        times.append(ms)
        stop(app)
    app, _, _ = launch(offline)
    settle(app)
    cpu, memory = idle_cpu(app, 20), footprint_mb(app.pid)
    stop(app)
    return {"threads": threads, "launch_ms": sorted(times), "launch_median_ms": median(times), "idle_cpu_percent": cpu, "memory_mb": round(memory, 1)}


class Demo:
    """testkit's fake GitHub, and a cache of its own that already synced once."""

    def __enter__(self):
        self.dir = tempfile.TemporaryDirectory(prefix="oxel-measure-")
        self.home = self.dir.name
        self.env = {"OXEL_HOME": self.home, "OXEL_GITHUB": f"http://127.0.0.1:{PORT}", "OXEL_FAKE_TOKENS": "1:demo-1"}
        server = {**os.environ, "DEMO_LONG_LOG": "100000"}
        self.server = subprocess.Popen(
            [DEMO, str(PORT)],
            env=server,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        ready = _start_reader(self.server)
        try:
            started = ready.get(timeout=30)
        except Empty:
            started = None
        if not started:
            self.server.kill()
            self.server.wait()
            self.dir.cleanup()
            sys.exit("Demo server did not start within 30 seconds.")
        app, _, _ = launch(**self.env)
        time.sleep(4)  # the first sync
        stop(app)
        return self

    def __exit__(self, *_):
        self.server.terminate()
        try:
            self.server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.server.kill()
            self.server.wait()
        self.dir.cleanup()

    def open(self, routes, timing):
        """Starts the app with these tabs."""
        saved = json.dumps({"places": [{"account": 1, "route": route} for route in routes], "active": 0})
        with sqlite3.connect(os.path.join(self.home, "oxel.db")) as db:
            db.execute("INSERT OR REPLACE INTO setting (key, value) VALUES ('tabs', ?)", (saved,))
        db.close()
        app, _, threads = launch(**self.env, OXEL_TIMING=timing)
        return app, threads

    def tour(self):
        app, threads = self.open(TABS, "tabs")
        times = []
        while found := re.search(r"tab \d+ after (\d+) ms", line(app)):
            times.append(int(found[1]))
        if len(times) != len(TABS):
            app.kill()
            sys.exit(f"Only {len(times)} of {len(TABS)} tabs opened.")
        return app, times, threads


def demo():
    with Demo() as at:
        app, _, _ = at.tour()  # fills the cache
        stop(app)
        launches = []
        for _ in range(5):
            app, ms, _ = launch(**at.env)
            launches.append(ms)
            stop(app)
        app, times, threads = at.tour()
        cpu, memory = idle_cpu(app, 10), footprint_mb(app.pid)
        stop(app)
    return {"threads": threads, "launch_ms": sorted(launches), "launch_median_ms": median(launches), "tab_ms": times, "tab_median_ms": median(times), "idle_cpu_percent": cpu, "memory_mb": round(memory, 1)}


def large():
    with Demo() as at:
        app, _ = at.open(list(LARGE.values()), "scroll")
        pages = {}
        while (text := line(app, 60)) and "tabs done" not in text:
            if found := re.search(r"scrolled (\d+): median ([\d.]+) ms, slowest ([\d.]+) ms, (\d+) late", text):
                numbers = {"median_ms": float(found[2]), "slowest_ms": float(found[3]), "late": int(found[4])}
                pages[list(LARGE)[int(found[1]) - 1]] = numbers
        memory = footprint_mb(app.pid)
        stop(app)
    if len(pages) != len(LARGE):
        sys.exit(f"Only {len(pages)} of {len(LARGE)} pages were scrolled.")
    return {"pages": pages, "slowest_median_ms": max(p["median_ms"] for p in pages.values()), "large_memory_mb": round(memory, 1)}


def rounds(count):
    with Demo() as at:
        app, _, _ = at.tour()
        stop(app)
        memory = []
        # The first pages fill caches that have a limit, so growth counts from there.
        for n in (10, count):
            app, _ = at.open(TABS, f"rounds:{n}")
            while "tabs done" not in line(app, 60 + n * 5):
                pass
            time.sleep(3)
            memory.append(footprint_mb(app.pid))
            stop(app)
    return {"page_changes": count * len(TABS), "after_100_mb": round(memory[0], 1), "after_all_mb": round(memory[1], 1), "grown_mb": round(memory[1] - memory[0], 1)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--demo", action="store_true")
    parser.add_argument("--large", action="store_true")
    parser.add_argument("--rounds", type=int)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--json")
    args = parser.parse_args()

    if args.large:
        result = large()
    elif args.rounds:
        result = rounds(args.rounds)
    else:
        result = demo() if args.demo else real(args.offline)
    print(json.dumps(result))
    if args.json:
        with open(args.json, "w") as f:
            json.dump(result, f)
    if args.check:
        over = [f"{name} is {result[name]}, the limit is {limit}" for name, limit in LIMITS.items() if result.get(name, 0) > limit]
        if over:
            sys.exit("Too slow or too big: " + "; ".join(over))


if __name__ == "__main__":
    main()
