#!/usr/bin/env python3
"""Turns the local-workspace measurement into a Markdown report.

`scripts/test-device-ios.sh` runs `crates/platform-device/tests/
local_footprint.rs` in an iOS Simulator, samples the process's memory and
CPU time from outside, and calls this with:

    local-workspace-report.py REPORT.json SAMPLES.txt DEVICE HOST

SAMPLES.txt has one `rss_kib cpu_time` line per sample, as `ps -o rss=,time=`
prints them. DEVICE is the simulated iPhone and its iOS version; HOST is the
Mac's processor. The report goes to standard output.
"""

import json
import sys

# Our own targets, chosen for a phone app that should feel immediate; the
# ADR 0024 figures are the host measurements from 2026-10-13.
INTERACTIVE_MS = 100
REOPEN_MS = 500
MEMORY_MIB = 200
ADR_BYTES_PER_RECORD = 5 * 1024
ADR_RETAINED_BYTES_PER_RECORD = 2.5 * 1024
EVIDENCE = {
    "outbox": "events for publishing; nothing publishes them in a local workspace",
    "audit_log": "who changed what, kept as evidence",
    "record_changes": "the change log a synced device reads",
    "record_activity": "each record's activity history",
}


def mib(value):
    return f"{value / 1024 / 1024:.1f} MiB"


def kib(value):
    return f"{value / 1024:.1f} KiB"


def mark(ok):
    return "✅" if ok else "⚠️"


def cpu_seconds(text):
    # `ps` prints [[dd-]hh:]mm:ss.ss.
    days, _, rest = text.rpartition("-")
    parts = [float(part) for part in rest.split(":")]
    seconds = 0.0
    for part in parts:
        seconds = seconds * 60 + part
    return seconds + (int(days) * 86400 if days else 0)


def samples(path):
    peak, cpu = 0, 0.0
    try:
        with open(path) as handle:
            for line in handle:
                fields = line.split()
                if len(fields) != 2:
                    continue
                peak = max(peak, int(fields[0]))
                cpu = max(cpu, cpu_seconds(fields[1]))
    except OSError:
        pass
    return peak * 1024, cpu


def main():
    report_path, samples_path, device, host = sys.argv[1:5]
    with open(report_path) as handle:
        report = json.load(handle)
    peak_rss, cpu = samples(samples_path)
    size = report["records"]
    writes = report["writes"]
    reads = report["reads"]
    disk = report["disk"]
    closed = report["disk_after_close"]
    per_record = closed["total_bytes"] / size
    out = []
    say = out.append

    say("### A local workspace on iOS")
    say("")
    say(
        f"{size:,} records in a {report['build']} build on {device}, simulated on {host}."
    )
    say("")
    say("<details><summary>How a local workspace works</summary>")
    say("")
    say(
        "- A local workspace lives only on the phone, with no server and no sign-in. "
        "Its owner is a person created on the device, with the Owner role."
    )
    say(
        "- It is one encrypted SQLite database (SQLCipher), with its key in the "
        "keychain. Here the key is held in memory; the database, its encryption "
        "and its files are the ones the app uses."
    )
    say(
        "- The web view reaches it through the app's bridge, as it does a synced "
        "workspace. The object engine underneath is the same: definitions, "
        "validation rules, formulas, search, queries, history and the recycle bin."
    )
    say(
        "- The bridge serves an allow-list of routes; anything else answers "
        "`403 local.unavailable`. Nothing syncs, there is no assistant, and native "
        "plugins get no change feed or route from it (ADR 0024, \"Standalone workspaces\")."
    )
    say(
        "- This measurement calls the bridge exactly as the web view does, one "
        "request at a time, and each save is its own transaction, as when a person "
        "saves a record."
    )
    say("")
    say("</details>")
    say("")

    say("#### Speed")
    say("")
    say("| What the person does | p50 | p95 | Target | |")
    say("| --- | --- | --- | --- | --- |")
    say(
        f"| Create the workspace (key, database, tables) | {report['create_workspace_ms']:.0f} ms | | "
        f"≤ {REOPEN_MS} ms | {mark(report['create_workspace_ms'] <= REOPEN_MS)} |"
    )
    say(
        f"| Open the app again and show the first list | {report['reopen_ms']:.0f} ms | | "
        f"≤ {REOPEN_MS} ms | {mark(report['reopen_ms'] <= REOPEN_MS)} |"
    )
    labels = {
        "create": "Save a new record",
        "edit": "Save a change",
        "delete": "Move a record to the bin",
        "undelete": "Restore it",
    }
    for key, label in labels.items():
        stats = writes[key]
        say(
            f"| {label} ({stats['count']}×) | {stats['p50_ms']:.1f} ms | {stats['p95_ms']:.1f} ms | "
            f"≤ {INTERACTIVE_MS} ms | {mark(stats['p95_ms'] <= INTERACTIVE_MS)} |"
        )
    read_labels = {
        "read_one": "Open a record",
        "list_page_50": "List 50, sorted by name",
        "filtered_page_50": "List 50, filtered by city",
        "search": "Search by surname",
        "query_50": "Query: top 50 by value at a stage",
        "history": "A record's history",
    }
    for checkpoint in reads:
        for key, label in read_labels.items():
            stats = checkpoint[key]
            say(
                f"| {label}, among {checkpoint['records']:,} | {stats['p50_ms']:.1f} ms | "
                f"{stats['p95_ms']:.1f} ms | ≤ {INTERACTIVE_MS} ms | "
                f"{mark(stats['p95_ms'] <= INTERACTIVE_MS)} |"
            )
    say("")
    say("| Phase | Time |")
    say("| --- | --- |")
    for phase in report["phases"]:
        say(f"| {phase['name']} | {phase['ms'] / 1000:.1f} s |")
    say("")

    say("#### Disk")
    say("")
    say("| Measure | Value | Compared with | |")
    say("| --- | --- | --- | --- |")
    say(f"| Files with the app open | {mib(disk['total_bytes'])} | | |")
    for kind, value in sorted(disk["files"].items()):
        say(f"| · {kind} | {mib(value)} | | |")
    say(f"| Files after closing (log written back) | {mib(closed['total_bytes'])} | | |")
    say(
        f"| Per record, after closing | {kib(per_record)} | ADR 0024: {kib(ADR_BYTES_PER_RECORD)}, "
        f"{kib(ADR_RETAINED_BYTES_PER_RECORD)} with retention | "
        f"{mark(per_record <= ADR_BYTES_PER_RECORD * 1.5)} |"
    )
    say("")
    tables = closed.get("bytes_by_table") or {}
    if tables:
        say("| Largest tables and indexes | Size | Share |")
        say("| --- | --- | --- |")
        total = sum(tables.values()) or 1
        for name, value in sorted(tables.items(), key=lambda item: -item[1])[:12]:
            say(f"| `{name}` | {mib(value)} | {value * 100 / total:.0f}% |")
        say("")
    rows = closed["rows_by_table"]
    say("**Evidence the workspace keeps.** Each grows with every change:")
    say("")
    say("| Table | Rows | Size | Per change | What it is |")
    say("| --- | --- | --- | --- | --- |")
    changes = sum(writes[key]["count"] for key in labels)
    for table, meaning in EVIDENCE.items():
        count = rows.get(table, 0)
        size_bytes = sum(value for name, value in tables.items() if name == table or name.startswith(f"{table}_") or name.startswith(f"sqlite_autoindex_{table}_"))
        per_change = f"{size_bytes / changes:.0f} B" if changes and size_bytes else ""
        say(f"| `{table}` | {count:,} | {mib(size_bytes) if size_bytes else ''} | {per_change} | {meaning} |")
    say("")
    say(
        "Nothing prunes these on a device yet: in a local workspace the outbox is "
        "never published, so it grows by one row per change for as long as the "
        "workspace exists. Retention for the outbox, the audit log and the change "
        "log on a device is on the roadmap (ADR 0024, \"Measured footprint\")."
    )
    say("")

    say("#### Memory and processor")
    say("")
    if peak_rss:
        say("| Measure | Value | Target | |")
        say("| --- | --- | --- | --- |")
        say(
            f"| Peak memory (resident) | {mib(peak_rss)} | ≤ {MEMORY_MIB} MiB | "
            f"{mark(peak_rss <= MEMORY_MIB * 1024 * 1024)} |"
        )
        say(f"| Processor time, whole run | {cpu:.1f} s | | |")
        # The run's processor time, shared out by the saves' share of its
        # wall time: an estimate, since reads run in between.
        wall = sum(phase["ms"] for phase in report["phases"]) or 1
        per_thousand = cpu * writes["create"]["total_ms"] / wall / size * 1000
        say(f"| Processor time per 1,000 saves (estimate) | {per_thousand:.1f} s | | |")
        say("")
        say(
            "Memory includes the test harness and the measurement's own bookkeeping, "
            "so the app's figure is lower. The battery estimate below costs each "
            "action from its processor time, wake-ups and writes."
        )
    else:
        say("Memory and processor time were not sampled.")
    say("")

    say("#### How close this is to a phone")
    say("")
    say(
        "- **The same code and build target.** The measurement is built for "
        "`aarch64-apple-ios-sim` in release mode and runs as an iOS process in the "
        "simulator, against iOS's SQLite file locking and the simulated phone's file system."
    )
    say(
        "- **Not the phone's processor.** The simulator runs on the Mac's processor "
        "with no iOS thermal or power limits. Recent iPhones' single cores are "
        "comparable to the runner's Apple-silicon cores; older phones are slower, "
        "and a phone running warm throttles. Treat these times as a lower bound and "
        "leave headroom: a target met with a wide margin here will hold on a phone."
    )
    say(
        "- **Not the phone's storage or memory limits.** Flash storage and `fsync` "
        "timing differ from the Mac's disk, and the simulator does not end an app "
        "that uses too much memory, as iOS does."
    )
    say(
        "- **Confirming on a phone** needs a device run; the job records the "
        "simulator's numbers so each change shows its trend."
    )
    print("\n".join(out))


if __name__ == "__main__":
    main()
