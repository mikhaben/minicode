import csv
import dataclasses
import itertools
import os
import pathlib
import sys
from collections import Counter

root = pathlib.Path(os.environ["MINICODE_AUDIT_OUTPUT"]).resolve()
mode = sys.argv[1]
log = root / f"{mode}-probe.log"
trace = root / f"{mode}-syscalls.tsv"

@dataclasses.dataclass
class Boundary:
    ns: int
    pid: int
    label: str
    step: int
    disk_bytes: int
    detail: dict

@dataclasses.dataclass
class Call:
    ns: int
    pid: int
    op: str
    size: int
    offset: int
    commit: int
    path: str
    appended: int = 0

def read_bounds():
    rows = []
    for line in log.read_text().splitlines():
        if line.startswith("boundary "):
            _, ns, pid, label, step, disk, *detail = line.split()
            rows.append(Boundary(int(ns), int(pid), label, int(step), int(disk),
                                 dict(e.split("=") for e in detail)))
    return rows

def read_calls():
    high = Counter()
    rows = []
    for ns, pid, op, size, offset, commit, path in csv.reader(trace.open(), delimiter="\t"):
        call = Call(int(ns), int(pid), op, int(size), int(offset), int(commit), path)
        if op == "truncate":
            high[path] = call.offset
        elif call.offset >= 0:
            end = call.offset + call.size
            if end > high[path]:
                call.appended = end - max(high[path], call.offset)
                high[path] = end
        rows.append(call)
    return rows

def tally(times):
    files = Counter()
    out = Counter()
    for c in times:
        if c.op in ("pwrite", "write", "writev"):
            files[c.path] += c.size
            if c.path.endswith("-wal"):
                out["wal_bytes"] += c.size
                out["wal_appended_bytes"] += c.appended
                if c.size == 24 and (c.offset - 32) % 4120 == 0:
                    out["wal_frames"] += 1
                    out["commits"] += int(bool(c.commit))
            if c.path.endswith("/host.db") and c.op == "pwrite":
                assert c.size % 4096 == 0 and c.offset % 4096 == 0, c
                out["db_pages_written"] += c.size // 4096
        if c.op == "fsync":
            out["fsyncs"] += 1
    return files, out

bounds = read_bounds()
calls = read_calls()
assert bounds and calls, "missing boundary or write trace"
columns = ["case", "step", "reply", "body", "search", "session", "commits", "fsyncs", "wal_frames",
           "wal_bytes", "wal_appended_bytes", "db_pages_written", "disk_bytes"]
totals = {}
phase_files = {}
with (root / f"{mode}-windows.tsv").open("w") as file:
    writer = csv.DictWriter(file, fieldnames=columns, delimiter="\t")
    writer.writeheader()
    for before, after in itertools.pairwise(bounds):
        if before.label == after.label or (before.label.startswith("reply-") and after.label == "settled"):
            label = before.label if before.label == after.label else "settle-" + before.label[6:]
        elif before.label == "start" and after.label.startswith("reply-"):
            label = "start-" + after.label[6:]
        else:
            continue
        selected = [c for c in calls if before.ns < c.ns <= after.ns and c.pid == before.pid]
        files, stats = tally(selected)
        stats["disk_bytes"] = after.disk_bytes - before.disk_bytes
        if label == after.label:
            stats.update({k: int(v) for k, v in after.detail.items() if k != "rev"})
        writer.writerow({"case": label, "step": after.step,
                         **{k: stats[k] for k in columns[2:]}})
        totals.setdefault(label, Counter()).update(stats)
        phase_files.setdefault(label, Counter()).update(files)
for label, total in totals.items():
    print(label, dict(sorted(total.items())))
    for path, size in sorted(phase_files[label].items()):
        print(f"  {path}\t{size}")
