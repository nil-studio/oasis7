"""Stream Full test output and report Linux resource pressure even during long tests."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import threading
import time


def sample():
    cpu = list(map(int, Path('/proc/stat').read_text().splitlines()[0].split()[1:9]))
    mem = {line.split(':')[0]: int(line.split()[1])
           for line in Path('/proc/meminfo').read_text().splitlines()}
    return sum(cpu), cpu[3], cpu[4], mem['MemAvailable'] // 1024, shutil.disk_usage('.').free >> 20


def monitor(stop, start, shard):
    previous = sample()
    warned = False
    while not stop.wait(60):
        current = sample()
        total = max(1, current[0] - previous[0])
        idle = (current[1] - previous[1]) / total
        wait = (current[2] - previous[2]) / total
        previous = current
        elapsed = time.monotonic() - start
        print(f'full shard={shard} elapsed={elapsed:.0f}s cpu_busy={1-idle-wait:.1%} '
              f'iowait={wait:.1%} available_mib={current[3]} disk_free_mib={current[4]}', flush=True)
        if not warned and elapsed >= 165 * 60:
            print(f'::warning::Full {shard} exceeded 165 minutes in test tier (210 minute job limit)', flush=True)
            warned = True


def main():
    shard = os.environ['OASIS7_FULL_SHARD']
    hit = os.environ.get('FULL_CACHE_HIT') == 'true'
    print(f'full shard={shard} dependency_exact_hit={hit}', flush=True)
    start = time.monotonic()
    stop = threading.Event()
    threading.Thread(target=monitor, args=(stop, start, shard), daemon=True).start()
    durations = []
    suite = 'unknown'
    with subprocess.Popen(sys.argv[1:], stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as process:
        for line in process.stdout:
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()
            if b'Running' in line and b'/deps/' in line:
                match = re.search(rb'/deps/([a-zA-Z0-9_-]+)', line)
                if match:
                    suite = match[1].decode()
            if b'test result:' in line:
                result = re.search(rb'finished in ([0-9]+(?:\.[0-9]+)?)s', line)
                if result:
                    durations.append((float(result[1]), suite))
    stop.set()
    with open(os.environ['GITHUB_STEP_SUMMARY'], 'a') as out:
        print(f'### Full {shard} · {time.monotonic()-start:.0f}s · dependency exact hit: {hit}', file=out)
        for seconds, name in sorted(durations, reverse=True)[:15]:
            print(f'- `{name}` {seconds:.2f}s', file=out)
    return process.returncode


if __name__ == '__main__':
    sys.exit(main())
