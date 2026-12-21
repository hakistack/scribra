"""Builds markdown tables from the raw benchmark outputs (criterion text,
latency, alloc) of the head, wip and final runs."""
import re
import sys

S = sys.argv[1]
UNITS = {"ns": 1e-9, "µs": 1e-6, "us": 1e-6, "ms": 1e-3, "s": 1.0}


def secs(value, unit):
    return float(value) * UNITS[unit]


def fmt(t):
    if t is None:
        return "–"
    if t < 1e-6:
        return f"{t * 1e9:.0f} ns"
    if t < 1e-3:
        return f"{t * 1e6:.1f} µs" if t < 1e-4 else f"{t * 1e6:.0f} µs"
    if t < 1:
        return f"{t * 1e3:.2f} ms" if t < 1e-2 else f"{t * 1e3:.1f} ms"
    return f"{t:.2f} s"


def criterion(label):
    text = open(f"{S}/criterion-{label}.txt").read()
    out = {}
    name = None
    for line in text.splitlines():
        m = re.match(r"^(\S+)\s+time:\s+\[(\S+) (\S+) (\S+) (\S+) (\S+) (\S+)\]", line)
        if m:
            out[m.group(1)] = secs(m.group(4), m.group(5))
            continue
        m = re.match(r"^(\S+)\s*$", line)
        if m and not line.startswith(("Benchmarking", "Found", "Gnuplot", "change", "Performance", "No change", "Warning")):
            name = m.group(1)
            continue
        m = re.match(r"^\s+time:\s+\[(\S+) (\S+) (\S+) (\S+) (\S+) (\S+)\]", line)
        if m and name:
            out[name] = secs(m.group(3), m.group(4))
            name = None
    return out


def latency(label):
    rows, conc = {}, {}
    for line in open(f"{S}/latency-{label}.txt"):
        p = line.split()
        if len(p) >= 12 and "/" in p[0] and p[1].isdigit():
            rows[p[0]] = (secs(p[4], p[5]), secs(p[6], p[7]), secs(p[8], p[9]))
        elif len(p) >= 10 and "/" in p[0] and p[1].isdigit():
            rows[p[0]] = (secs(p[2], p[3]), secs(p[4], p[5]), secs(p[6], p[7]))
        elif len(p) >= 10 and p[1].isdigit() and p[3].endswith("x"):
            conc[(p[0], int(p[1]))] = (float(p[2]), p[3], secs(p[4], p[5]), secs(p[8], p[9]))
    return rows, conc


def alloc(label):
    rows, stream, threads = {}, {}, {}
    for line in open(f"{S}/alloc-{label}.txt"):
        p = line.split()
        if len(p) == 7 and "/" in p[0] and p[1].isdigit():
            rows[p[0]] = tuple(int(x) for x in p[1:])
        elif len(p) == 4 and p[0].isdigit():
            stream[int(p[0])] = tuple(int(x) for x in p[1:])
        elif len(p) == 3 and "/" in p[0] and p[1].isdigit():
            threads[int(p[1])] = int(p[2])
    return rows, stream, threads


def ratio(a, b):
    if a is None or b is None or b == 0:
        return "–"
    return f"{a / b:.2f}×"


def main():
    labels = sys.argv[2:]
    crit = {l: criterion(l) for l in labels}
    lat = {l: latency(l) for l in labels}
    al = {l: alloc(l) for l in labels}
    base, last = labels[0], labels[-1]
    print("## warm render (criterion mean)\n")
    print("| Workload | " + " | ".join(labels) + f" | {base}/{last} |")
    print("| --- |" + " ---: |" * (len(labels) + 1))
    for name in crit[base]:
        if "/" not in name:
            continue
        vals = [crit[l].get(name) for l in labels]
        print(f"| `{name}` | " + " | ".join(fmt(v) for v in vals) + f" | {ratio(vals[0], vals[-1])} |")
    print("\n## latency p50 / p99\n")
    print("| Workload | " + " | ".join(f"{l} p50 | {l} p99" for l in labels) + " |")
    print("| --- |" + " ---: |" * (2 * len(labels)))
    for name, _ in lat[base][0].items():
        cells = []
        for l in labels:
            r = lat[l][0].get(name)
            cells += [fmt(r[0]) if r else "–", fmt(r[2]) if r else "–"]
        print(f"| `{name}` | " + " | ".join(cells) + " |")
    print("\n## concurrency (renders/s, scaling vs 1 thread, p99)\n")
    print("| Workload | threads | " + " | ".join(f"{l} renders/s | {l} scaling | {l} p99" for l in labels) + " |")
    print("| --- | ---: |" + " ---: |" * (3 * len(labels)))
    for key in lat[base][1]:
        cells = []
        for l in labels:
            c = lat[l][1].get(key)
            cells += [f"{c[0]:,.0f}" if c else "–", c[1] if c else "–", fmt(c[3]) if c else "–"]
        print(f"| {key[0]} | {key[1]} | " + " | ".join(cells) + " |")
    print("\n## allocations per render (and bytes)\n")
    print("| Workload | " + " | ".join(f"{l} allocs | {l} bytes" for l in labels) + " | peak " + " | peak ".join(labels) + " |")
    print("| --- |" + " ---: |" * (3 * len(labels)))
    for name in al[base][0]:
        cells, peaks = [], []
        for l in labels:
            r = al[l][0].get(name)
            cells += [f"{r[2]:,}" if r else "–", f"{r[3]:,}" if r else "–"]
            peaks.append(f"{r[5]:,}" if r else "–")
        print(f"| `{name}` | " + " | ".join(cells) + " | " + " | ".join(peaks) + " |")
    print("\n## compile allocations\n")
    print("| Workload | " + " | ".join(f"{l} allocs | {l} bytes" for l in labels) + " |")
    print("| --- |" + " ---: |" * (2 * len(labels)))
    for name in al[base][0]:
        cells = []
        for l in labels:
            r = al[l][0].get(name)
            cells += [f"{r[0]:,}" if r else "–", f"{r[1]:,}" if r else "–"]
        print(f"| `{name}` | " + " | ".join(cells) + " |")
    print("\n## streaming peak heap (bytes)\n")
    print("| Output | " + " | ".join(f"{l} sink | {l} String" for l in labels) + " |")
    print("| --- |" + " ---: |" * (2 * len(labels)))
    for size in al[base][1]:
        cells = []
        for l in labels:
            r = al[l][1].get(size)
            cells += [f"{r[1]:,}" if r else "–", f"{r[2]:,}" if r else "–"]
        print(f"| {size:,} | " + " | ".join(cells) + " |")
    print("\n## peak heap with N threads (typical_page_100)\n")
    print("| Threads | " + " | ".join(labels) + " |")
    print("| ---: |" + " ---: |" * len(labels))
    for n in al[base][2]:
        print(f"| {n} | " + " | ".join(f"{al[l][2].get(n, 0):,}" for l in labels) + " |")
    print("\n## other criterion groups\n")
    print("| Benchmark | " + " | ".join(labels) + f" | {base}/{last} |")
    print("| --- |" + " ---: |" * (len(labels) + 1))
    for name in crit[base]:
        if name.split("/")[0] in ("basic", "expression", "control", "data", "real"):
            continue
        vals = [crit[l].get(name) for l in labels]
        print(f"| `{name}` | " + " | ".join(fmt(v) for v in vals) + f" | {ratio(vals[0], vals[-1])} |")


main()
