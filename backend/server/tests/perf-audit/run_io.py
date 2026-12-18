import os
import pathlib
import shutil
import subprocess
import sys
import threading

root = pathlib.Path(os.environ["MINICODE_AUDIT_OUTPUT"]).resolve()
mode, binary, case = sys.argv[1:]
fifo_name = "idle-io.tsv" if mode == "idle" else f"{mode}.fifo"
fifo = root / fifo_name
os.mkfifo(fifo, 0o600)
hold = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)

def collect():
    with fifo.open("rb") as source, (root / f"{mode}-syscalls.tsv").open("wb") as target:
        shutil.copyfileobj(source, target, 64 * 1024)

reader = threading.Thread(target=collect)
reader.start()
env = dict(os.environ, MINICODE_AUDIT_OUTPUT=str(root), TMPDIR=str(root), MINICODE_TEST="1")
if mode != "idle":
    env.update(DYLD_INSERT_LIBRARIES=str(root / "write_trace.dylib"),
               MINICODE_AUDIT_IO_TRACE=str(fifo), MINICODE_AUDIT_IO_ROOT=str(root))
try:
    with subprocess.Popen([binary, "--exact", case, "--ignored", "--nocapture"],
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env) as process:
        with (root / f"{mode}-probe.log").open("wb") as output:
            for line in process.stdout:
                output.write(line)
                output.flush()
        result = process.wait()
finally:
    os.close(hold)
    reader.join()
    fifo.unlink()
sys.exit(result)
