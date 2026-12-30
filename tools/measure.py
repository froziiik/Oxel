#!/usr/bin/env python3
"""Measures launch time, memory and idle CPU of a release build. Read-only on GitHub.

Usage: tools/measure.py [--offline] [--json FILE]     OXEL_HOME picks the cache.
       tools/measure.py --demo [--check]              Ten tabs on testkit's demo GitHub.
       tools/measure.py --large [--check]             Scrolls very long pages of the demo and times their frames.
       tools/measure.py --rounds 100 [--check]        Goes through the ten tabs so often and compares the memory.
Close other busy programs first. --offline runs the app in a sandbox without any network.
These three need `cargo build --release -p oxel -p testkit`. --check fails above the limits below.
"""
import argparse, json, os, re, select, signal, sqlite3, subprocess, sys, tempfile, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
APP = os.path.join(ROOT, "target/release/oxel")
DEMO = os.path.join(ROOT, "target/release/demo")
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


def line(app, wait=30):
    """The next line the app prints, or a clear failure instead of hanging."""
    ready, _, _ = select.select([app.stdout], [], [], wait)
    text = app.stdout.readline() if ready else ""
    if not text:
        app.kill()
        sys.exit(f"The app printed nothing for {wait} seconds.")
    return text


def launch(offline=False, **extra):
    env = {**os.environ, "OXEL_READ_ONLY": "1", "OXEL_TIMING": "1", **extra}
    command = [APP]
    if offline:
        command = ["sandbox-exec", "-p", "(version 1)(allow default)(deny network*)", APP]
    # Unbuffered, so `select` in `line` sees everything there is.
    app = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
    app.stdout = os.fdopen(os.dup(app.stdout.fileno()), "r", buffering=1)
    found = re.search(r"after (\d+) ms with (\d+)", line(app))
    if not found:
        app.kill()
        sys.exit("The app didn't report its first frame.")
    return app, int(found[1]), int(found[2])


def stop(app):
    app.kill()
    app.wait()
    time.sleep(0.5)


def cpu_seconds(pid):
    minutes, seconds = subprocess.check_output(["ps", "-o", "cputime=", "-p", str(pid)], text=True).strip().split(":")[-2:]
    return int(minutes) * 60 + float(seconds)


def footprint_mb(pid):
    text = subprocess.check_output(["footprint", "-p", str(pid)], text=True, stderr=subprocess.DEVNULL)
    number, unit = re.search(r"Footprint: ([\d.]+) (KB|MB|GB)", text).groups()
    return float(number) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}[unit]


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
        self.server = subprocess.Popen([DEMO, str(PORT)], env=server, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.server.stdout.readline()
        app, _, _ = launch(**self.env)
        time.sleep(4)  # the first sync
        stop(app)
        return self

    def __exit__(self, *_):
        self.server.send_signal(signal.SIGTERM)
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


args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
args.add_argument("--offline", action="store_true")
args.add_argument("--demo", action="store_true")
args.add_argument("--large", action="store_true")
args.add_argument("--rounds", type=int)
args.add_argument("--check", action="store_true")
args.add_argument("--json")
args = args.parse_args()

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
