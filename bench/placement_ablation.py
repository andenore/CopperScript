#!/usr/bin/env python3
"""Placement ablation table for the placement benchmark boards.

Runs each ladder board tagged `placement` (or the boards named with
--only) with every placement feature on, with each of channel replication,
density spreading and row structure switched off singly, and with all three
off (`--placement-ablate`, a diagnostic option), once through `plan-layout`
and once through a bounded `route-board`, and prints one table. Board options
come from bench/ladder.json: `plan-layout` gets the placement subset of them,
`route-board` all of them. Standard library only.

    python bench/placement_ablation.py --copper target/release/copper --out build/ablation

`copper bench bench/ladder.json --tags placement --extra-arg=--placement-ablate
--extra-arg=NAME` routes one ablation of the ladder boards; this script adds the
plan metrics and every variant in one table.

Outputs under --out: <board>/<variant>/plan/ (placed.kicad_pcb, placement.json,
progress.log) and .../route/ (board.kicad_pcb, route-report.json, route.log),
results.json and results.md.
"""

import argparse
import concurrent.futures
import json
import os
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))

VARIANTS = [
    ("all on", None),
    ("no replication", "replication"),
    ("no spreading", "spreading"),
    ("no rows", "rows"),
    ("all off", "replication,spreading,rows"),
]

# The ladder options `plan-layout` accepts: flags, then options with a value.
PLAN_FLAGS = {"--locked", "--offline", "--no-check", "--allow-proxy-footprints"}
PLAN_VALUED = {
    "--footprint-root", "--layers", "--fab-profile", "--candidates", "--placement-grid-mm", "--escape-margin-mm",
    "--escape-transit-lanes", "--decoupling-placement-trials", "--placement-refinement-passes",
    "--escape-spacing-passes", "--width-mm", "--height-mm", "--hard-macro", "--placement-templates",
}


def expand(text):
    return os.path.expandvars(text)


def load_boards(ladder, tags, only):
    with open(ladder, encoding="utf-8") as handle:
        entries = json.load(handle)["boards"]
    boards = []
    for entry in entries:
        if only:
            if entry["name"] not in only:
                continue
        elif not set(tags) & set(entry.get("tags", [])):
            continue
        project = expand(str(entry.get("project", ".")))
        if not os.path.isabs(project):
            project = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(ladder)), project))
        boards.append({
            "name": entry["name"],
            "project": project,
            "source": entry.get("source", "board.copper"),
            "args": [expand(str(arg)) for arg in entry.get("args", [])],
            "timeout_s": float(entry.get("timeout_s", 1800)),
        })
    return boards


def plan_args(args):
    """The placement subset of a ladder entry's route-board options."""
    kept, index = [], 0
    while index < len(args):
        arg = args[index]
        name = arg.split("=", 1)[0]
        if name in PLAN_FLAGS:
            kept.append(arg)
        elif name in PLAN_VALUED:
            kept.append(arg)
            if "=" not in arg and index + 1 < len(args):
                index += 1
                kept.append(args[index])
        elif "=" not in arg and index + 1 < len(args) and not args[index + 1].startswith("--"):
            index += 1  # a route-only option's value
        index += 1
    return kept


def run(command, cwd, log_path, timeout):
    started = time.monotonic()
    with open(log_path, "w", encoding="utf-8") as log:
        log.write(" ".join(command) + "\n")
        log.flush()
        try:
            completed = subprocess.run(command, cwd=cwd, stdout=log, stderr=subprocess.STDOUT, timeout=timeout,
                                       stdin=subprocess.DEVNULL)
            code = completed.returncode
        except subprocess.TimeoutExpired:
            code = None
    return code, round(time.monotonic() - started, 1)


def spreading(progress_path, seed):
    """`density_spread:CROWDING:STRENGTH` events (ppm) of one seed, in order."""
    events = []
    if not os.path.isfile(progress_path):
        return events
    with open(progress_path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            if "density_spread:" not in line or not line.startswith("PROGRESS "):
                continue
            try:
                details = json.loads(line[len("PROGRESS "):])["details"]
            except (ValueError, KeyError):
                continue
            if details.get("seed") == seed:
                _, crowding, strength = details["stage"].split(":")
                events.append([int(crowding), int(strength)])
    return events


METRICS = [
    "weighted_wire_length_nm", "half_perimeter_wire_length_nm", "crossing_count", "estimated_via_count",
    "congestion_overflow", "escape_channel_deficit_nm", "length_budget_excess_nm", "constraint_penalty_nm",
    "group_spread_nm", "row_defect_nm", "repeat_row_defect_nm", "channel_replicas_applied",
    "channel_replicas_fallen_back", "repeat_replica_deviation_nm",
]


def plan(copper, board, variant, ablate, out):
    directory = os.path.join(out, board["name"], variant.replace(" ", "-"), "plan")
    os.makedirs(directory, exist_ok=True)
    report = os.path.join(directory, "placement.json")
    progress = os.path.join(directory, "progress.log")
    command = [copper, "plan-layout", board["source"], *plan_args(board["args"]), "--progress",
               "-o", os.path.join(directory, "placed.kicad_pcb"), "--report", report]
    if ablate:
        command += ["--placement-ablate", ablate]
    started = time.monotonic()
    with open(os.path.join(directory, "plan.log"), "w", encoding="utf-8") as log, \
            open(progress, "w", encoding="utf-8") as err:
        log.write(" ".join(command) + "\n")
        log.flush()
        try:
            code = subprocess.run(command, cwd=board["project"], stdout=log, stderr=err,
                                  timeout=board["timeout_s"], stdin=subprocess.DEVNULL).returncode
        except subprocess.TimeoutExpired:
            code = None
    record = {"exit_code": code, "elapsed_s": round(time.monotonic() - started, 1)}
    if code is None or not os.path.isfile(report):
        record["status"] = "timeout" if code is None else "error"
        return record
    with open(report, encoding="utf-8") as handle:
        document = json.load(handle)
    selected = next(c for c in document["candidates"] if c["selected"])
    record["status"] = "completed"
    record["candidate"] = selected["id"]
    record["metrics"] = {key: document["metrics"].get(key) for key in METRICS}
    replication = document.get("structure", {}).get("repeats", {}).get("replication") or {}
    record["unreplicated"] = replication.get("unreplicated")
    record["replica_sets"] = replication.get("sets")
    record["spreading_ppm"] = spreading(progress, selected["seed"])
    return record


def route(copper, board, variant, ablate, out):
    directory = os.path.join(out, board["name"], variant.replace(" ", "-"), "route")
    os.makedirs(directory, exist_ok=True)
    report = os.path.join(directory, "route-report.json")
    command = [copper, "route-board", board["source"], *board["args"], "--report", report,
               "-o", os.path.join(directory, "board.kicad_pcb")]
    if ablate:
        command += ["--placement-ablate", ablate]
    code, elapsed = run(command, board["project"], os.path.join(directory, "route.log"), board["timeout_s"])
    record = {"exit_code": code, "elapsed_s": elapsed}
    if code is None:
        record["status"] = "timeout"
        return record
    if code not in (0, 1) or not os.path.isfile(report):
        record["status"] = "error"
        return record
    with open(report, encoding="utf-8") as handle:
        document = json.load(handle)
    summary = document.get("summary") or {}
    signal, copper_summary = summary.get("signal", {}), summary.get("copper", {})
    native = summary.get("native") or {}
    record.update({
        "status": "completed",
        "route_status": document.get("status"),
        "nets": signal.get("nets"),
        "open_nets": signal.get("open_nets"),
        "connections": signal.get("connections"),
        "opens": signal.get("opens"),
        "length_mm": copper_summary.get("track_length_mm"),
        "vias": copper_summary.get("vias"),
        "drc_errors": (summary.get("drc") or {}).get("errors"),
        "native_passed": native.get("passed"),
        "native_violations": native.get("violations"),
        "native_unconnected": native.get("unconnected"),
    })
    return record


def mm(nm):
    return "-" if nm is None else f"{nm / 1e6:.1f}"


def cell(value):
    return "-" if value is None else str(value)


def table(results):
    lines = [
        "| Board | Variant | Weighted WL mm | Crossings | Est. vias | Escape deficit mm | Length excess mm | "
        "Group spread mm | Row defect mm (group / repeat) | Replicas applied / fallen back | Spreading strength | "
        "Plan s | Routed nets | Opens / connections | Copper mm | Vias | Native DRC | Route s |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | "
        "---: | --- | ---: |",
    ]
    for item in results:
        p, r = item.get("plan") or {}, item.get("route") or {}
        m = p.get("metrics") or {}
        if p.get("status") == "completed":
            spread = p.get("spreading_ppm") or []
            strength = "0" if not spread else " / ".join(f"{s / 1e4:.1f} %" for _, s in spread)
            replicas = f"{cell(m.get('channel_replicas_applied'))} / {cell(m.get('channel_replicas_fallen_back'))}"
            if p.get("unreplicated"):
                replicas += " (rerun kept)"
            plan_cells = [mm(m.get("weighted_wire_length_nm")), cell(m.get("crossing_count")),
                          cell(m.get("estimated_via_count")), f"{(m.get('escape_channel_deficit_nm') or 0) / 1e6:.2f}",
                          mm(m.get("length_budget_excess_nm")), mm(m.get("group_spread_nm")),
                          f"{mm(m.get('row_defect_nm'))} / {mm(m.get('repeat_row_defect_nm'))}", replicas, strength,
                          cell(p.get("elapsed_s"))]
        else:
            plan_cells = [p.get("status", "-")] + ["-"] * 8 + [cell(p.get("elapsed_s"))]
        if r.get("status") == "completed":
            nets = r.get("nets")
            open_nets = len(r.get("open_nets") or [])
            routed = "-" if nets is None else f"{nets - open_nets} / {nets}"
            native = "pass" if r.get("native_passed") else (
                f"fail ({cell(r.get('native_violations'))} viol., {cell(r.get('native_unconnected'))} unconn.)")
            route_cells = [routed, f"{cell(r.get('opens'))} / {cell(r.get('connections'))}",
                           cell(r.get("length_mm")), cell(r.get("vias")), native, cell(r.get("elapsed_s"))]
        elif r:
            route_cells = [r.get("status", "-")] + ["-"] * 4 + [cell(r.get("elapsed_s"))]
        else:
            route_cells = ["not run"] + ["-"] * 5
        lines.append("| " + " | ".join([item["board"], item["variant"], *plan_cells, *route_cells]) + " |")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--copper", default="copper", help="the copper binary to measure")
    parser.add_argument("--out", required=True, help="output directory; runs overwrite earlier ones there")
    parser.add_argument("--ladder", default=os.path.join(HERE, "ladder.json"))
    parser.add_argument("--tags", default="placement", help="comma-separated ladder tags to run")
    parser.add_argument("--only", default="", help="comma-separated board names (overrides --tags)")
    parser.add_argument("--variants", default="", help="comma-separated variant names (default: all five)")
    parser.add_argument("--no-route", action="store_true", help="plan only")
    parser.add_argument("--jobs", type=int, default=1, help="runs at once")
    options = parser.parse_args()
    copper = os.path.abspath(options.copper) if os.path.sep in options.copper or "/" in options.copper else options.copper
    boards = load_boards(options.ladder, options.tags.split(","), [n for n in options.only.split(",") if n])
    if not boards:
        sys.exit("no ladder board matches")
    wanted = [v for v in options.variants.split(",") if v]
    variants = [v for v in VARIANTS if not wanted or v[0] in wanted]
    os.makedirs(options.out, exist_ok=True)
    jobs = []
    for board in boards:
        for variant, ablate in variants:
            jobs.append((board, variant, ablate))

    def work(job):
        board, variant, ablate = job
        result = {"board": board["name"], "variant": variant, "ablate": ablate}
        result["plan"] = plan(copper, board, variant, ablate, options.out)
        if not options.no_route:
            result["route"] = route(copper, board, variant, ablate, options.out)
        print(f"[ablation] {board['name']} / {variant}: plan {result['plan'].get('status')} "
              f"{result['plan'].get('elapsed_s')}s, route {(result.get('route') or {}).get('route_status', '-')}",
              flush=True)
        return result

    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, options.jobs)) as pool:
        results = list(pool.map(work, jobs))
    with open(os.path.join(options.out, "results.json"), "w", encoding="utf-8") as handle:
        json.dump({"copper": copper, "ladder": options.ladder, "results": results}, handle, indent=2)
        handle.write("\n")
    text = table(results)
    with open(os.path.join(options.out, "results.md"), "w", encoding="utf-8") as handle:
        handle.write(text)
    print(text)


if __name__ == "__main__":
    main()
