"""Run synthetic worker fixtures from this directory on Linux with Python 3."""

import concurrent.futures
import json
import math
import resource
import statistics
import subprocess
import sys
import time

FIXTURES = {
    "pure": (
        "export default async function(_,v) { return v.x * 2; }",
        [],
        84,
    ),
    "store": (
        """export default async function(ctx,v) {
            const db = ctx.store('tasks');
            const item = await db.get(v.tenant);
            return db.create({ total:item.total+1 });
        }""",
        [("store.get", {"total": 1}), ("store.create", {"total": 2})],
        {"total": 2},
    ),
    "mcp": (
        """export default async function(ctx) {
            const list = cursor => ctx.mcp('remote').callTool({name:'list', arguments:{cursor}});
            const first = await list(null);
            return (await list(first.next)).items;
        }""",
        [("mcp.callTool", {"next": "b"}), ("mcp.callTool", {"items": [3]})],
        [3],
    ),
}


def run(job):
    name, tenant = job
    source, calls, expected = FIXTURES[name]
    request = json.dumps({"source": source, "input": {"tenant": tenant, "x": 42}})
    start = time.perf_counter_ns()
    host = 0
    with subprocess.Popen(
        [sys.argv[1]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as worker:
        print(request, file=worker.stdin, flush=True)
        for method, reply in calls:
            line = worker.stdout.readline()
            before = time.perf_counter_ns()
            frame = json.loads(line)
            assert frame["call"] == method, frame
            if method == "store.get":
                assert frame["args"] == ["tasks", tenant], frame
            print(json.dumps({"result": reply}), file=worker.stdin, flush=True)
            host += time.perf_counter_ns() - before
        result = json.loads(worker.stdout.readline())
        assert result == {"result": expected}, result
        assert worker.wait() == 0
    return (time.perf_counter_ns() - start) / 1e6, host / 1e3


def benchmark(name, workers, count=100):
    jobs = [
        (name or list(FIXTURES)[i % 3], "t" + str(i % workers)) for i in range(count)
    ]
    start = time.perf_counter()
    with concurrent.futures.ThreadPoolExecutor(workers) as pool:
        latency, broker = zip(*pool.map(run, jobs))
    seconds = time.perf_counter() - start
    ranks = [sorted(latency)[math.ceil(p * count) - 1] for p in (.50, .95, .99)]
    print(
        f"{name or 'mixed'} x{workers}: p50/95/99 ms",
        *(round(t, 2) for t in ranks),
        f"{count / seconds:.1f} req/s; median broker {statistics.median(broker):.1f} us",
    )


if __name__ == "__main__":
    print(f"First pure process: {run(('pure', 't0'))[0]:.2f} ms")
    for fixture in FIXTURES:
        benchmark(fixture, 1)
    benchmark(None, 4)
    print("Max child RSS (KiB):", resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
