"""Generate JSON and static HTML reports from measured Saboteur sessions."""

import argparse
from collections import defaultdict
from datetime import datetime
from html import escape
import json
import os
from pathlib import Path
import re
from statistics import median
from urllib.parse import quote


SESSION_SUFFIX = re.compile(r"(.+)-s([0-9]+)(?:-replay)?")
HANG_FIELDS = ("hang", "workload_timed_out", "workload_stalled")
REPLAY_SCRIPTS = {
    "virtio-blk": "scripts/short-run.sh",
    "virtio-i2c": "scripts/i2c-session.sh",
}
# Drivers shipped by QNX. Until a finding against one is triaged (and disclosed to QNX if it is a bug), the
# default public report shows only its category; --private writes the full detail to private/report/.
QNX_SUPPLIED = {"devb-virtio"}
REDACTED_FIELDS = ("mutator", "seed", "replay", "raw", "notes")
MEASUREMENTS = (
    "silent_corruptions", "io_errors", "kernel_alive", "restart_ms_samples",
)
SUMMARY_COLUMNS = {
    "cases_run": "Cases run",
    "fault_cases": "Fault cases",
    "crashes": "Crashes",
    "hangs": "Hangs",
    "silent_corruption_cases": "Silent corruption cases",
    "silent_corrupt_bytes_total": "Silent corrupt bytes",
    "kernel_survived_pct": "Kernel survival (%)",
    "kernel_known": "Kernel outcomes measured",
    "median_restart_ms": "Median restart (ms)",
    "restart_samples": "Restart samples",
}
FINDING_COLUMNS = {
    "id": "Case", "kind": "Finding", "device": "Device",
    "mutator": "Mutator", "seed": "Seed", "replay": "Replay command",
}
CASE_COLUMNS = {
    "id": "Case", "device": "Device", "driver": "Driver",
    "mutator": "Mutator", "seed": "Seed", "is_control": "Control",
    "crashed": "Crashed", "hung": "Hung", "silent_corruptions": "Silent corruptions",
    "io_errors": "I/O errors", "kernel_alive": "Kernel alive",
    "restart_ms_samples": "Restart samples (ms)", "recovered": "Recovered",
    "replay_of": "Replay of", "replay": "Replay command", "raw": "Raw logs",
    "notes": "Notes",
}


def raw_links(data, results, out, artifacts, session, device="virtio-blk"):
    # artifact names: <kind>-<session>.<ext> for blk, <kind>-i2c-<session>.<ext> for i2c
    prefix = "i2c-" if device == "virtio-i2c" else ""
    paths = [path for path in artifacts if session
             and re.fullmatch(rf"(guest|events)-{re.escape(prefix + session)}(-replay)?\.(log|jsonl)", path.name)]
    for field in ("guest_log", "events"):
        value = data.get(field)
        if not value:
            continue
        path = Path(value)
        if not path.is_absolute():
            # Producers record paths prefixed by the results directory name.
            if path.parts[0] == results.name:
                path = results.parent / path
            else:
                path = results / path
        paths.append(path)
    return list(dict.fromkeys(os.path.relpath(path, out) for path in paths))


def normalize(path, results, out, artifacts):
    data = json.loads(path.read_text(encoding="utf-8"))
    case_id = path.stem.removeprefix("short-")
    device = data.get("device", "virtio-i2c" if "i2c" in path.name else "virtio-blk")
    filename_session = case_id.removeprefix("i2c-") if device == "virtio-i2c" else case_id
    match = SESSION_SUFFIX.fullmatch(filename_session)
    mutator = data.get("mutator", match[1] if match else None)
    seed = data.get("seed", int(match[2]) if match else None)
    session = f"{mutator}-s{seed}" if mutator is not None and seed is not None else None
    special_replay = None
    if isinstance(mutator, str) and mutator.endswith("-raw"):
        # raw /dev/hd1 run (cache bypass) has its own script; the mutator itself is the base name
        mutator = mutator.removesuffix("-raw")
        special_replay = f"scripts/silent-corrupt-raw.sh {seed}"

    alive = data.get("driver_alive")
    downs = data.get("driver_downs", 0)
    crashed = None
    if alive is False or (downs is not None and downs > 0):
        crashed = True
    elif alive is True and downs == 0:
        crashed = False

    hung = None
    if any(field in data for field in HANG_FIELDS):
        hung = any(data.get(field) is True for field in HANG_FIELDS)

    replay = data.get("replay") or data.get("replay_command") or special_replay
    replay_generated = not replay and session is not None and device in REPLAY_SCRIPTS
    if replay_generated:
        replay = f"{REPLAY_SCRIPTS[device]} {mutator} {seed}"

    case = {
        "id": case_id,
        "device": device,
        "driver": data.get("driver", "devb-virtio" if device == "virtio-blk" else None),
        "mutator": mutator,
        "seed": seed,
        "crashed": crashed,
        "hung": hung,
        **{field: data.get(field) for field in MEASUREMENTS},
        "recovered": data.get("recovered_benign_iter_ok"),
        "replay": replay,
        "replay_generated": replay_generated,
        "raw": raw_links(data, results, out, artifacts, session, device),
        "notes": data.get("observation", data.get("note")),
        "is_control": mutator == "benign",
    }
    if case_id.endswith("-replay"):
        case["replay_of"] = case_id.removesuffix("-replay")
    return case


def summarize(cases):
    sessions = [case for case in cases if "replay_of" not in case]
    corruptions = [case["silent_corruptions"] for case in sessions
                   if case["silent_corruptions"] is not None]
    kernel = [case["kernel_alive"] for case in sessions if case["kernel_alive"] is not None]
    samples = [sample for case in sessions for sample in case["restart_ms_samples"] or []]
    return {
        "cases_run": len(sessions),
        "fault_cases": sum(not case["is_control"] for case in sessions),
        "crashes": sum(case["crashed"] is True for case in sessions),
        "hangs": sum(case["hung"] is True for case in sessions),
        "silent_corruption_cases": sum(count > 0 for count in corruptions),
        "silent_corrupt_bytes_total": sum(corruptions) if corruptions else None,
        "kernel_survived_pct": round(100 * sum(kernel) / len(kernel), 1) if kernel else None,
        "kernel_known": len(kernel),
        "median_restart_ms": median(samples) if samples else None,
        "restart_samples": len(samples),
    }


def collect_findings(cases):
    fields = ("id", "device", "mutator", "seed", "replay", "replay_generated")
    for case in cases:
        if case["is_control"]:
            continue
        outcomes = {
            "crash": case["crashed"],
            "hang": case["hung"],
            "silent_corruption": (case["silent_corruptions"] or 0) > 0,
        }
        for kind, occurred in outcomes.items():
            if occurred:
                yield {"kind": kind, **{field: case[field] for field in fields}}


def display(value):
    if value is None:
        return "not measured"
    if isinstance(value, (bool, list)):
        return escape(json.dumps(value))
    return escape(str(value))


def cell(row, field):
    value = row.get(field)
    if field == "replay" and value is not None:
        label = " (suggested, not the original command)" if row["replay_generated"] else ""
        return f"<code>{display(value)}</code>{escape(label)}"
    if field == "raw":
        return "<br>".join(
            f'<a href="{escape(quote(link))}">{escape(link)}</a>' for link in value
        ) or display(None)
    return display(value)


def table(columns, rows):
    headers = "".join(f'<th scope="col">{escape(label)}</th>' for label in columns.values())
    body = "".join(
        "<tr>" + "".join(f"<td>{cell(row, field)}</td>" for field in columns) + "</tr>"
        for row in rows
    )
    return f'<div class="table"><table><thead><tr>{headers}</tr></thead><tbody>{body}</tbody></table></div>'


def render_html(report):
    tiles = "".join(
        f"<div><dt>{escape(label)}</dt><dd>{display(report['summary'][field])}</dd></div>"
        for field, label in SUMMARY_COLUMNS.items()
    )
    devices = [{"device": device, **summary} for device, summary in report["by_device"].items()]
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Saboteur run report</title>
<style>
body {{ font: 1rem/1.5 system-ui, sans-serif; margin: 2rem; color: #17212b; }}
dl {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(10rem, 1fr)); gap: .75rem; }}
dl div {{ background: #eef3f8; padding: .75rem; }}
dd {{ margin: .25rem 0 0; font-size: 1.25rem; font-weight: bold; }}
.table {{ overflow-x: auto; }}
table {{ border-collapse: collapse; width: 100%; }}
th, td {{ border-bottom: 1px solid #ccd5df; padding: .5rem; text-align: left; vertical-align: top; }}
th {{ background: #eef3f8; }}
code {{ overflow-wrap: anywhere; }}
footer {{ margin-top: 2rem; }}
</style>
</head>
<body>
<main>
<h1>Saboteur run report</h1>
<dl>{tiles}</dl>
<h2>By device</h2>
{table({"device": "Device", **SUMMARY_COLUMNS}, devices)}
<h2>Findings</h2>
{"<p><em>" + escape(report["redaction"]) + "</em></p>" if report.get("redaction") else ""}
{table(FINDING_COLUMNS, report["findings"]) if report["findings"] else "<p>No findings.</p>"}
<h2>All cases</h2>
{table(CASE_COLUMNS, report["cases"])}
</main>
<footer>Every number is read from results/*.json; empty cells were not measured.</footer>
</body>
</html>
"""


def redact(report):
    """Public mode: fault cases against QNX-supplied drivers keep only their category and counts."""
    hidden = set()
    for case in report["cases"]:
        # conservative: every fault case against a QNX-supplied driver (free-text notes can describe a stall
        # that the structured fields do not record)
        if case.get("driver") in QNX_SUPPLIED and not case["is_control"]:
            hidden.add(case["id"])
            for field in REDACTED_FIELDS:
                case[field] = [] if field == "raw" else None
            case["id"] = "redacted"
            case["redacted"] = True
    for f in report["findings"]:
        if f["id"] in hidden:
            for field in ("id", "mutator", "seed", "replay"):
                f[field] = "redacted"
            f["replay_generated"] = False
    report["redaction"] = (f"{len(hidden)} case(s) against QNX-supplied drivers show category only; "
                           "details are kept privately pending triage") if hidden else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--results", type=Path, default=Path("results"))
    parser.add_argument("--out", type=Path, default=Path("results/report"))
    parser.add_argument("--glob", default="short-*.json")
    parser.add_argument("--private", action="store_true",
                        help="keep finding details for QNX-supplied drivers (writes to private/report)")
    args = parser.parse_args()
    if args.private and args.out == Path("results/report"):
        args.out = Path("private/report")

    inputs = sorted(path for path in args.results.glob(args.glob) if path.is_file())
    artifacts = sorted(
        path for pattern in ("guest-*.log", "events-*.jsonl")
        for path in args.results.glob(pattern) if path.is_file()
    )
    cases = [normalize(path, args.results, args.out, artifacts) for path in inputs]
    by_device = defaultdict(list)
    for case in cases:
        by_device[case["device"]].append(case)
    report = {
        "generated_at": datetime.now().astimezone().isoformat(),
        "inputs": [str(path) for path in inputs],
        "summary": summarize(cases),
        "by_device": {device: summarize(group) for device, group in sorted(by_device.items())},
        "cases": cases,
        "findings": list(collect_findings(cases)),
    }
    if not args.private:
        redact(report)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    (args.out / "index.html").write_text(render_html(report), encoding="utf-8")
    print(json.dumps(report["summary"], indent=2))


if __name__ == "__main__":
    main()
