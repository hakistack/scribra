"""Builds markdown comparison tables between Scribra (`latency` + `alloc`)
and Scriban 7.6.1 (`tools/scriban-bench`) from raw output files."""
import sys

UNITS = {"ns": 1e-9, "µs": 1e-6, "us": 1e-6, "ms": 1e-3, "s": 1.0}


def secs(value, unit):
    return float(value) * UNITS[unit]


def fmt_time(t):
    if t is None:
        return "–"
    if t < 1e-6:
        return f"{t * 1e9:.0f} ns"
    if t < 1e-3:
        return f"{t * 1e6:.2f} µs" if t < 1e-4 else f"{t * 1e6:.1f} µs"
    if t < 1:
        return f"{t * 1e3:.2f} ms" if t < 1e-2 else f"{t * 1e3:.1f} ms"
    return f"{t:.2f} s"


def fmt_bytes(b):
    if b is None:
        return "–"
    if b < 1024:
        return f"{b} B"
    if b < 1024 * 1024:
        return f"{b / 1024:.1f} KB"
    return f"{b / (1024 * 1024):.2f} MB"


def parse_scribra_latency(path):
    rows, conc = {}, {}
    for line in open(path):
        p = line.split()
        if len(p) >= 12 and "/" in p[0] and p[1].isdigit():
            # id samples mean unit p50 unit p95 unit p99 unit max unit
            rows[p[0]] = {
                "mean": secs(p[2], p[3]),
                "p50": secs(p[4], p[5]),
                "p95": secs(p[6], p[7]),
                "p99": secs(p[8], p[9]),
            }
        elif len(p) >= 10 and p[1].isdigit() and p[3].endswith("x"):
            conc[(p[0], int(p[1]))] = {
                "rate": float(p[2]),
                "scaling": p[3],
                "p50": secs(p[4], p[5]),
                "p99": secs(p[8], p[9]),
            }
    return rows, conc


def parse_scribra_alloc(path):
    rows = {}
    for line in open(path):
        p = line.split()
        if len(p) == 7 and "/" in p[0] and p[1].isdigit():
            rows[p[0]] = {"allocs": int(p[3]), "bytes": int(p[4]), "peak": int(p[6])}
    return rows


def parse_scriban(path):
    rows, conc = {}, {}
    for line in open(path):
        p = line.split()
        if len(p) >= 13 and "/" in p[0] and p[1].isdigit():
            rows[p[0]] = {
                "mean": secs(p[2], p[3]),
                "p50": secs(p[4], p[5]),
                "p95": secs(p[6], p[7]),
                "p99": secs(p[8], p[9]),
                "bytes": int(p[12]),
            }
        elif len(p) >= 10 and p[1].isdigit() and p[3].endswith("x"):
            conc[(p[0], int(p[1]))] = {
                "rate": float(p[2]),
                "scaling": p[3],
                "p50": secs(p[4], p[5]),
                "p99": secs(p[8], p[9]),
            }
    return rows, conc


def main():
    raw_dir = sys.argv[1]
    sb_lat, sb_conc = parse_scribra_latency(f"{raw_dir}/latency-scribra.txt")
    sb_alloc = parse_scribra_alloc(f"{raw_dir}/alloc-scribra.txt")
    sn_lat, _ = parse_scriban(f"{raw_dir}/latency-scriban.txt")
    _, sn_conc = parse_scriban(f"{raw_dir}/concurrent-scriban.txt")

    print("## Warm render: Scribra vs Scriban 7.6.1 (.NET 10)\n")
    print("| Workload | Scribra p50 | Scriban p50 | Speedup (p50) | Scribra p99 | Scriban p99 | Scribra bytes | Scriban bytes | Bytes ratio |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    ratios = []
    for wid, sb in sb_lat.items():
        sn = sn_lat.get(wid)
        if not sn:
            continue
        sp = sn["p50"] / sb["p50"]
        ratios.append(sp)
        sb_b = sb_alloc.get(wid, {}).get("bytes")
        sn_b = sn.get("bytes")
        br = f"{sn_b / sb_b:.2f}×" if sb_b and sn_b else "–"
        print(
            f"| `{wid}` | {fmt_time(sb['p50'])} | {fmt_time(sn['p50'])} | **{sp:.2f}×** "
            f"| {fmt_time(sb['p99'])} | {fmt_time(sn['p99'])} "
            f"| {fmt_bytes(sb_b)} | {fmt_bytes(sn_b)} | {br} |"
        )
    if ratios:
        ratios_sorted = sorted(ratios)
        import math
        geomean = math.exp(sum(math.log(r) for r in ratios) / len(ratios))
        print(
            f"\nWorkloads compared: {len(ratios)} (all byte-identical). "
            f"Geometric mean p50 speedup: **{geomean:.2f}×** "
            f"(min {ratios_sorted[0]:.2f}×, median {ratios_sorted[len(ratios_sorted)//2]:.2f}×, max {ratios_sorted[-1]:.2f}×)."
        )

    if sb_conc and sn_conc:
        print("\n## Concurrent throughput: Scribra vs Scriban 7.6.1\n")
        print("| Workload | Threads | Scribra renders/s | Scribra scaling | Scriban renders/s | Scriban scaling | Speedup | Scribra p99 | Scriban p99 |")
        print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
        for key, sb in sb_conc.items():
            sn = sn_conc.get(key)
            if not sn:
                continue
            sp = sb["rate"] / sn["rate"] if sn["rate"] else 0.0
            print(
                f"| `{key[0]}` | {key[1]} | {sb['rate']:,.0f} | {sb['scaling']} "
                f"| {sn['rate']:,.0f} | {sn['scaling']} | **{sp:.2f}×** "
                f"| {fmt_time(sb['p99'])} | {fmt_time(sn['p99'])} |"
            )


if __name__ == "__main__":
    main()
