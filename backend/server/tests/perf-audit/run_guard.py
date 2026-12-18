import ctypes
import os
import pathlib
import select
import subprocess
import sys
import tempfile
import time

root = pathlib.Path(os.environ["MINICODE_AUDIT_OUTPUT"]).resolve()
host = pathlib.Path(sys.argv[1]).resolve()
library = root / "guard_trace.dylib"
MIN_TICKS = 599
MAX_WAKEUPS_PER_TICK = 1.05
SAMPLE_SECONDS = 61
lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
lib.clock_gettime_nsec_np.argtypes = [ctypes.c_uint]
lib.clock_gettime_nsec_np.restype = ctypes.c_uint64
lib.proc_pid_rusage.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p]

class Usage(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_ubyte * 16), ("counters", ctypes.c_uint64 * 10)]

def count(pid):
    now = lib.clock_gettime_nsec_np(4)
    usage = Usage()
    if lib.proc_pid_rusage(pid, 0, ctypes.byref(usage)) != 0:
        raise OSError(ctypes.get_errno(), f"proc_pid_rusage {pid}")
    return now, usage.counters[3]

def measurement(group):
    children = []
    tick_counts = []
    total_wakeups = 0
    with tempfile.TemporaryDirectory(prefix="guard-audit-", dir=root) as sandbox:
        try:
            for index in range(group):
                trace = root / f"guard-{group}-{index}.tsv"
                parent_read, parent_write = os.pipe()
                ready_read, ready_write = os.pipe()
                try:
                    env = {
                        "HOME": sandbox, "TMPDIR": sandbox, "PATH": "/usr/bin:/bin",
                        "MINICODE_TEST": "1", "MINICODE_TEST_ROOT": sandbox,
                        "MINICODE_GUARD_FD": str(parent_read),
                        "DYLD_INSERT_LIBRARIES": str(library),
                        "MINICODE_AUDIT_GUARD_TRACE": str(trace),
                        "MINICODE_AUDIT_GUARD_READY": str(ready_write),
                    }
                    with (root / f"guard-{group}-{index}.stderr").open("wb") as error:
                        process = subprocess.Popen(
                            [host, "guard", "--", "/bin/cat"],
                            env=env, cwd=sandbox, start_new_session=True,
                            pass_fds=(parent_read, ready_write),
                            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=error,
                        )
                finally:
                    os.close(parent_read)
                    os.close(ready_write)
                children.append((process, parent_write, ready_read, trace))
            for process, _, ready_read, _ in children:
                if not select.select([ready_read], [], [], 10)[0] or os.read(ready_read, 1) != b"T":
                    raise RuntimeError(f"guard {process.pid} did not reach initial child scan")
            before = [count(process.pid) for process, _, _, _ in children]
            time.sleep(SAMPLE_SECONDS)
            after = [count(process.pid) for process, _, _, _ in children]
            for (process, _, _, trace), (start, wake0), (end, wake1) in zip(children, before, after):
                process.stdin.close()
                if process.wait(timeout=10) != 0:
                    raise RuntimeError(f"guard {process.pid} exited {process.returncode}")
                with trace.open() as file:
                    header = file.readline().strip()
                    if header != "lost\t0":
                        raise RuntimeError(f"{trace}: event capacity 8192, {header}")
                    events = [line.split() for line in file]
                rows = [(kind, int(timeout), int(result))
                        for at, kind, timeout, result in events if start < int(at) <= end]
                ticks = [rows_result for kind, _, rows_result in rows if kind == "T"]
                if not ticks or max(ticks) >= 16:
                    raise RuntimeError(f"expected a single 16-slot tracking scan per tick, saw {ticks}")
                waits = [(timeout, result) for kind, timeout, result in rows if kind == "K"]
                positive = [(timeout, result) for timeout, result in waits if timeout > 0]
                tick_counts.append(len(ticks))
                total_wakeups += wake1 - wake0
                print(f"group={group} pid={process.pid} start_ns={start} end_ns={end} "
                      f"ticks={len(ticks)} timed_returns={len(positive)} "
                      f"expired={sum(result == 0 for _, result in positive)} "
                      f"short_3ms={sum(timeout <= 3_000_000 for timeout, _ in positive)} "
                      f"zero_timeout={sum(timeout == 0 for timeout, _ in waits)} "
                      f"untimed={sum(timeout < 0 for timeout, _ in waits)} "
                      f"wakeups={wake1-wake0} trace={trace}", flush=True)
        finally:
            for process, parent_write, ready_read, _ in children:
                os.close(ready_read)
                os.close(parent_write)
                if process.stdin and not process.stdin.closed:
                    process.stdin.close()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)
    total_ticks = sum(tick_counts)
    ratio = total_wakeups / total_ticks
    print(f"group={group} ticks={total_ticks} wakeups={total_wakeups} wakeups_per_tick={ratio:.4f}", flush=True)
    return min(tick_counts) >= MIN_TICKS and ratio <= MAX_WAKEUPS_PER_TICK

if not all([measurement(1), measurement(10)]):
    sys.exit(f"expected at least {MIN_TICKS} ticks per guard and at most {MAX_WAKEUPS_PER_TICK} wakeups per tick per group")
