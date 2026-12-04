#!/usr/bin/env python3
"""Writes web/src/data/bench.json: every certified vs-pandas lane, as the scorecard counts it.

It imports the repository's own census (scripts/gen_perf_scorecard.py and
scripts/current_loss_census.py), so the site cannot disagree with
artifacts/perf/SCORECARD.md: same rows, same "newest certified row per lane"
rule, same geomeans. It adds what the chart needs from each row (the two p50s,
the bootstrap CI of the ratio, the threads each arm used) and the hardware
the rows came from. The host's name is left out.

Usage: python3 web/tools/bench.py
"""

from __future__ import annotations

import json
import math
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

from gen_perf_scorecard import scan, summarize  # noqa: E402
from current_loss_census import measured_date  # noqa: E402

BENCH = ROOT / "artifacts" / "bench"
OUT = ROOT / "web" / "src" / "data" / "bench.json"


def row_of(file: str, key: tuple) -> tuple[dict, dict]:
    with open(BENCH / file, encoding="utf-8") as handle:
        document = json.load(handle)
    for row in document["results"]:
        if (row.get("category"), row.get("workload"), row.get("size"), row.get("dtype")) == key:
            return document, row
    raise KeyError(f"{key} not in {file}")


def main() -> int:
    scanned = scan(BENCH)
    summary = summarize(scanned)
    lanes = []
    hosts = {}
    for key, record in sorted(scanned["certified"].items(), key=lambda kv: kv[1]["ratio"]):
        document, row = row_of(record["file"], key)
        ci = (row.get("median_ci_gate") or {}).get("effect_median_ratio_ci_95") or [None, None]
        fp = row.get("frankenpandas") or {}
        pd = row.get("pandas") or {}
        lanes.append(
            {
                "category": key[0],
                "workload": key[1],
                "size": key[2],
                "dtype": key[3],
                "ratio": round(record["ratio"], 4),
                "ci": [None if v is None else round(v, 4) for v in ci],
                "fp_us": fp.get("p50_us"),
                "pd_us": pd.get("p50_us"),
                "fp_threads": record["fp_threads"],
                "pd_threads": record["pd_threads"],
                "measured": measured_date(record["measured"]),
                "stale": bool(record.get("stale_elf")),
            }
        )
        host = document.get("host_fingerprint") or {}
        cpu = host.get("cpu_model")
        if cpu:
            entry = hosts.setdefault(cpu, {"cpu": cpu, "lanes": 0})
            entry["lanes"] += 1
            entry["physical_cores"] = host.get("physical_cores")
            entry["logical_threads"] = host.get("logical_threads")
            entry["ram_gib"] = round((host.get("ram_bytes") or 0) / 2**30)
            entry["kernel"] = host.get("kernel")
        params = document.get("parameters") or {}
        square = params.get("balanced_square") or {}
        method = {
            "order": square.get("order"),
            "paired_rounds": params.get("paired_rounds"),
            "warmup_iterations": params.get("warmup_iterations"),
            "bootstrap_resamples": params.get("bootstrap_resamples"),
        }

    categories = {
        name: {
            "certified": cat["certified"],
            "lanes": cat["lanes"],
            "geomean": None if cat["geomean"] is None else round(cat["geomean"], 3),
            "losses": cat["losses"],
        }
        for name, cat in summary["categories"].items()
    }
    same_threads = [lane["ratio"] for lane in lanes if lane["fp_threads"] == lane["pd_threads"] == 1]
    out = {
        "source": "artifacts/bench via scripts/gen_perf_scorecard.py",
        "newest_row": measured_date(summary["newest_row"]),
        "certified_lanes": summary["certified_lanes"],
        "total_lanes": summary["total_lanes"],
        "rows": summary["rows"],
        "overall_geomean": round(summary["overall_geomean"], 3),
        "single_thread": {
            "lanes": len(same_threads),
            "geomean": round(math.exp(sum(math.log(r) for r in same_threads) / len(same_threads)), 3),
        },
        "wins": sum(1 for lane in lanes if lane["ratio"] >= 1.0),
        "losses": sum(1 for lane in lanes if lane["ratio"] < 1.0),
        "categories": categories,
        "hosts": list(hosts.values()),
        "method": method,
        "lanes": lanes,
    }
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(out, indent=1) + "\n", encoding="utf-8")
    print(
        f"{OUT.relative_to(ROOT)}: {out['certified_lanes']} certified lanes, "
        f"geomean {out['overall_geomean']}x, {out['losses']} losing, newest row {out['newest_row']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
