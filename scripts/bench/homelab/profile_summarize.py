#!/usr/bin/env python3
"""Summarize a profile_server.sh capture (results/homelab/profile/<key>.perf.txt).

Per recording slice: sample count (999 Hz, so samples / 9990 = cores used over
10 s), self time bucketed by where the code lives, kernel time by system call
(inclusive, from kernel call chains), and afterwards the system-call rate.

    profile_summarize.py <perf.txt> [--slices 5,6,7] [--top 25]

Buckets are by symbol prefix (see BUCKETS); anything unmatched is listed so a
wrong bucket is visible rather than silently folded into "other".

>>> bucket("stt-rust-axum", "tokio::runtime::scheduler::current_thread::Context::run")
'async runtime'
>>> bucket("[kernel.kallsyms]", "_copy_to_iter")
'kernel'
>>> bucket("stt-rust-sync", "<tungstenite::protocol::frame::FrameCodec>::read_frame")
'websocket'
>>> bucket("libc.so.6", "0x0000000000085845")
'libc (malloc, memcpy)'
"""
import argparse
import collections
import re
import sys

BUCKETS = [
    ("websocket", r"tungstenite|tokio_tungstenite|axum::extract::ws|sha1|utf8|base64"),
    ("async runtime", r"tokio::|futures_|futures::|mio::|core::future|core::task|std::task|tower|pin_project|parking_lot|<.*as core::future::future::Future>::poll"),
    ("http client to model", r"hyper|h2::|reqwest|http::|httparse|http_body|want::|ureq|rustls"),
    ("json", r"serde|itoa|ryu"),
    ("server's own code", r"stt_rust_axum::|stt_rust_sync::"),
    ("allocator and copies in Rust", r"alloc::|__rust_|__rdl_|bytes::|core::ptr|memcpy|memmove|malloc|free|realloc|compiler_builtins::mem"),
    ("std / other Rust", r"std::|core::|hashbrown|<"),
]


def bucket(dso, sym):
    if dso.startswith("[kernel") or dso == "[unknown]" and sym.startswith("0xffff"):
        return "kernel"
    if dso.startswith("libc") or dso.startswith("ld-linux"):
        return "libc (malloc, memcpy)"
    if dso == "[vdso]":
        return "vdso (clock)"
    for name, pat in BUCKETS:
        if re.search(pat, sym):
            return name
    return "unmatched"


LINE = re.compile(r"^\s*([\d.]+)%\s+(\S+)\s+\[[.k]\]\s+(.*)$")
INCL = re.compile(r"^\s*([\d.]+)%\s+([\d.]+)%\s+\[k\]\s+(\S+)")
CALLS = ("recvfrom", "epoll_wait", "writev", "sendto", "write", "futex")
SYSCALL = re.compile(r"^(?:__x64_sys_(\w+)|(do_syscall_64))$")


def parse(path):
    slices = collections.defaultdict(lambda: {"self": [], "incl": [], "threads": [], "samples": 0})
    stats, times, section, cur = [], {}, None, None
    for raw in open(path, errors="replace"):
        line = raw.split(" ", 1)[1].rstrip("\n") if raw[:2] == "20" else raw.rstrip("\n")
        if line.startswith("### "):
            parts = line.split()
            if parts[1] in ("record", "report") and len(parts) >= 4:
                cur, section = int(parts[2]), parts[3]
                if parts[1] == "record":
                    times.setdefault(cur, {})[parts[3]] = parts[4]
                    section = None
            elif parts[1] in ("stat", "syscalls"):
                section = parts[1]
                stats.append({"kind": parts[1], "at": parts[4], "rows": []})
            else:
                section = None
            continue
        if section == "self":
            m = re.match(r"^# Event count \(approx\.\): (\d+)", line)  # cpu-clock: nanoseconds
            if m:
                slices[cur]["samples"] = round(int(m.group(1)) * 999 / 1e9)
            m = LINE.match(line)
            if m:
                slices[cur]["self"].append((float(m.group(1)), m.group(2), m.group(3)))
        elif section == "inclusive":
            m = INCL.match(line)
            if m:
                slices[cur]["incl"].append((float(m.group(1)), m.group(3)))
        elif section == "threads":
            m = re.match(r"^\s*([\d.]+)%\s+(.*)$", line)
            if m:
                slices[cur]["threads"].append((float(m.group(1)), m.group(2).strip()))
        elif section in ("stat", "syscalls") and line.strip():
            stats[-1]["rows"].append(line.strip())
    return slices, times, stats


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("path")
    ap.add_argument("--slices", type=lambda s: [int(n) for n in s.split(",")], default=None)
    ap.add_argument("--top", type=int, default=25)
    a = ap.parse_args()
    slices, times, stats = parse(a.path)
    print("slice  start     samples  cores")
    for i in sorted(slices):
        t = times.get(i, {})
        print(f"{i:5d}  {t.get('start', '?'):8}  {slices[i]['samples']:7d}  {slices[i]['samples'] / 9990:.2f}")
    use = a.slices or [i for i in sorted(slices) if slices[i]["samples"] > 9000]
    if not use:
        sys.exit("no slice at full load; pass --slices")
    print(f"\nslices used: {use}")
    by_bucket, by_sym, syscalls, threads = (collections.Counter() for _ in range(4))
    for i in use:
        for pct, dso, sym in slices[i]["self"]:
            by_bucket[bucket(dso, sym)] += pct
            by_sym[(bucket(dso, sym), dso, sym)] += pct
        for pct, sym in slices[i]["incl"]:
            m = SYSCALL.match(sym)
            if m:
                syscalls[m.group(1) or "ALL SYSTEM CALLS"] += pct
        for pct, name in slices[i]["threads"]:
            threads[name] += pct
    n = len(use)
    listed = sum(by_bucket.values()) / n
    print(f"\nself time by bucket (% of samples, mean of slices; {listed:.1f}% listed, rest under 0.2% each)")
    for name, pct in by_bucket.most_common():
        print(f"  {pct / n:5.1f}  {name}")
    print("\ntime inside system calls (inclusive % of samples, mean of slices)")
    for name, pct in syscalls.most_common(14):
        print(f"  {pct / n:5.1f}  {name}")
    print("\nthreads (%)")
    for name, pct in threads.most_common(6):
        print(f"  {pct / n:5.1f}  {name}")
    print(f"\ntop {a.top} symbols")
    for (b, dso, sym), pct in by_sym.most_common(a.top):
        print(f"  {pct / n:5.2f}  [{b}] {sym[:110]}")
    un = [(p, s) for (b, d, s), p in by_sym.items() if b == "unmatched"]
    if un:
        print("\nunmatched symbols")
        for p, s in sorted(un, reverse=True)[:15]:
            print(f"  {p / n:5.2f}  {s[:110]}")
    if stats:
        print("\nsecond attempt, 5 s windows with the server busy (per second)")
        print("  at        cores  ctx-switches  " + "  ".join(f"{n:>10}" for n in CALLS))
        row = {}
        for st in stats:
            vals = {}
            for r in st["rows"]:
                m = re.match(r"^([\d.,]+)\s+(?:msec )?(?:syscalls:sys_enter_)?([\w-]+)", r)
                if m:
                    vals[m.group(2)] = float(m.group(1).replace(",", ""))
            if st["kind"] == "stat":
                row = {"at": st["at"], **vals}
            elif vals.get("recvfrom", 0) > 500000:
                calls = "  ".join(f"{vals.get(n, 0) / 5:10.0f}" for n in CALLS)
                print(f"  {row.get('at', '?'):8}  {row.get('task-clock', 0) / 5000:5.2f}  {row.get('context-switches', 0) / 5:12.0f}  {calls}")

if __name__ == "__main__":
    main()
