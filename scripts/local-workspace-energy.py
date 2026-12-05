#!/usr/bin/env python3
"""Estimates the battery each local-workspace action uses on a phone.

    local-workspace-energy.py MARKS.txt SAMPLES.jsonl MODEL.json [ENERGY.json]

- MARKS.txt is written by `crates/platform-device/tests/local_footprint.rs`
  (`LIMIARA_FOOTPRINT_MARKS`): one `action count begin_ns end_ns` line for
  each stretch of time the measurement spent on one kind of action.
- SAMPLES.jsonl is written by `scripts/rusage-sampler.py`: the process's
  processor time, wake-ups, bytes written and, where macOS reports it, its
  energy, sampled every 50 ms.
- MODEL.json is `scripts/battery-model.json`: the assumed power of each of
  those and the phone's battery.

The simulator has no battery, so nothing here is a battery reading. Each
action's processor time, wake-ups and writes are measured; the model turns
them into energy. The Markdown section goes to standard output and, when
ENERGY.json is given, the figures are written there too, so runs can be
compared over time.
"""

import bisect
import json
import sys

LABELS = {
    "create_workspace": "Create the workspace",
    "define": "Define an object with 11 fields and a rule",
    "create": "Save a new record",
    "edit": "Save a change",
    "delete_and_restore": "Move a record to the bin and restore it",
    "read_one": "Open a record",
    "list_page_50": "List 50, sorted by name",
    "filtered_page_50": "List 50, filtered by city",
    "search": "Search by surname",
    "query_50": "Query: top 50 by value at a stage",
    "history": "A record's history",
    "reopen": "Open the app again and show the first list",
    "lock_and_unlock": "Lock and unlock the phone, then show the list",
    "idle_second": "Open with nothing to do, per second",
}
COUNTERS = ("cpu_ns", "wakeups", "bytes_written", "energy_nj")


def read_marks(path):
    marks = []
    with open(path) as handle:
        for line in handle:
            fields = line.split()
            if len(fields) != 4:
                continue
            action, count, begun, ended = fields
            try:
                marks.append((action, int(count), int(begun), int(ended)))
            except ValueError:
                continue
    return marks


def read_samples(path):
    samples = []
    try:
        with open(path) as handle:
            for line in handle:
                try:
                    sample = json.loads(line)
                except ValueError:
                    continue
                if isinstance(sample, dict) and isinstance(sample.get("t_ns"), int):
                    samples.append(sample)
    except OSError:
        pass
    samples.sort(key=lambda sample: sample["t_ns"])
    return samples


def counter_at(samples, times, key, at):
    """A counter's value at `at`, read between the samples either side of it.
    None outside the sampled span."""
    if not samples or at < times[0] or at > times[-1]:
        return None
    index = bisect.bisect_left(times, at)
    if times[index] == at:
        return float(samples[index].get(key, 0))
    before, after = samples[index - 1], samples[index]
    share = (at - times[index - 1]) / (times[index] - times[index - 1])
    low, high = float(before.get(key, 0)), float(after.get(key, 0))
    return low + (high - low) * share


def attribute(marks, samples):
    """Each action's count, time and counter deltas, summed over its stretches.
    Stretches outside the sampled span are counted as unsampled."""
    times = [sample["t_ns"] for sample in samples]
    actions = {}
    for action, count, begun, ended in marks:
        entry = actions.setdefault(
            action,
            {"count": 0, "seconds": 0.0, "unsampled": 0, **{key: 0.0 for key in COUNTERS}},
        )
        deltas = {}
        for key in COUNTERS:
            start, end = counter_at(samples, times, key, begun), counter_at(samples, times, key, ended)
            if start is None or end is None:
                deltas = None
                break
            deltas[key] = max(0.0, end - start)
        if deltas is None:
            entry["unsampled"] += count
            continue
        entry["count"] += count
        entry["seconds"] += (ended - begun) / 1e9
        for key in COUNTERS:
            entry[key] += deltas[key]
    return actions


def estimate(actions, model):
    """Each action's energy per repetition, in millijoules, by the model."""
    power = model["power"]
    estimates = {}
    for action, entry in actions.items():
        count = entry["count"]
        if not count:
            continue
        processor = entry["cpu_ns"] / 1e9 * power["processor_watts"] * 1000
        wakeups = entry["wakeups"] * power["millijoules_per_wakeup"]
        storage = entry["bytes_written"] / (1024 * 1024) * power["millijoules_per_mib_written"]
        estimates[action] = {
            "count": count,
            "unsampled": entry["unsampled"],
            "ms": entry["seconds"] * 1000 / count,
            "cpu_ms": entry["cpu_ns"] / 1e6 / count,
            "wakeups": entry["wakeups"] / count,
            "bytes_written": entry["bytes_written"] / count,
            "processor_mj": processor / count,
            "wakeup_mj": wakeups / count,
            "storage_mj": storage / count,
            "mj": (processor + wakeups + storage) / count,
            "host_mj": entry["energy_nj"] / 1e6 / count,
        }
    return estimates


def battery_joules(model):
    battery = model["battery"]
    return battery["milliamp_hours"] / 1000 * 3600 * battery["volts"]


def percent(millijoules, model):
    return millijoules / 1000 / battery_joules(model) * 100


def day(estimates, model):
    """The day's actions, each with its count and energy, and what is missing."""
    rows, missing = [], []
    for action, count in model["day"]["actions"].items():
        if action not in estimates:
            missing.append(action)
            continue
        rows.append((action, count, estimates[action]["mj"] * count))
    return rows, missing


def figure(value, unit, digits=2):
    if value >= 100:
        return f"{value:,.0f} {unit}"
    return f"{value:.{digits}f} {unit}"


def mark(ok):
    return "✅" if ok else "⚠️"


def report(estimates, model, host_energy, actions=None):
    out = []
    say = out.append
    budgets = model["budgets"]
    say("#### Battery (estimated)")
    say("")
    say(
        "The simulator has no battery, so this is an estimate: each action's "
        "processor time, processor wake-ups and storage writes are measured from "
        "outside the process, and the power model in `scripts/battery-model.json` "
        "turns them into energy on a "
        f"{model['battery']['milliamp_hours']:,} mAh phone battery. The screen and "
        "the radio are left out. Readings on a real phone come from Power Profiler "
        "(`docs/operations/battery.md`)."
    )
    say("")
    if not estimates:
        say("No action was sampled, so there is no estimate.")
        return "\n".join(out)

    rows, missing = day(estimates, model)
    running_actions = set(model["day"].get("running", []))
    running = [row for row in rows if row[0] in running_actions]
    using = [row for row in rows if row[0] not in running_actions]
    running_mj = sum(energy for _, _, energy in running)
    using_mj = sum(energy for _, _, energy in using)
    day_percent = percent(running_mj + using_mj, model)
    running_percent = percent(running_mj, model)
    counts = {action: count for action, count, _ in rows}

    say("**Running a local workspace.** What keeping it running costs, whatever the person does in it:")
    say("")
    say("| Running cost | Estimate | Budget | |")
    say("| --- | --- | --- | --- |")
    if "reopen" in estimates:
        entry = estimates["reopen"]
        say(f"| Open the app on the workspace | {figure(entry['mj'], 'mJ', 1)} ({percent(entry['mj'], model):.5f}%) | | |")
    if "lock_and_unlock" in estimates:
        entry = estimates["lock_and_unlock"]
        say(
            f"| Each lock and unlock (the file is closed and opened again) | "
            f"{figure(entry['mj'], 'mJ', 1)} ({percent(entry['mj'], model):.5f}%) | | |"
        )
    if "idle_second" in estimates:
        hour = estimates["idle_second"]["mj"] * 3600
        hour_percent = percent(hour, model)
        say(
            f"| An hour open with nothing to do | {hour_percent:.3f}% of the battery "
            f"({estimates['idle_second']['wakeups']:.1f} wake-ups a second) "
            f"| ≤ {budgets['idle_hour_percent']}% | {mark(hour_percent <= budgets['idle_hour_percent'])} |"
        )
    say("| Locked, or in the background | Nothing expected: the file is closed and the app suspended (checked on a phone, `docs/operations/battery.md`) | | |")
    running_missing = [action for action in missing if action in running_actions]
    say(
        f"| A day running it: {counts.get('reopen', 0)} opens, {counts.get('lock_and_unlock', 0)} locks "
        f"and an hour open | {running_percent:.3f}% of the battery ({figure(running_mj / 1000, 'J')}) "
        f"| ≤ {budgets['running_day_percent']}% | "
        f"{mark(running_percent <= budgets['running_day_percent'] and not running_missing)} |"
    )
    say("")
    say("**Using it.** The day's actions on top of that, as in `scripts/battery-model.json`:")
    say("")
    say("| Day | Estimate | Budget | |")
    say("| --- | --- | --- | --- |")
    say(
        f"| {sum(count for _, count, _ in using):,} actions: saves, edits, opening records, lists, searches, queries, history "
        f"| {percent(using_mj, model):.3f}% of the battery ({figure(using_mj / 1000, 'J')}) | | |"
    )
    say(
        f"| A busy day in all, running and using it "
        f"| {day_percent:.3f}% of the battery ({figure((running_mj + using_mj) / 1000, 'J')}) "
        f"| ≤ {budgets['day_percent']}% | {mark(day_percent <= budgets['day_percent'] and not missing)} |"
    )
    say("")
    if missing:
        say(f"Not measured in this run, so missing from the day: {', '.join(missing)}.")
        say("")

    say("| Action | Count | Processor | Wake-ups | Written | Energy | Battery per 1,000 |")
    say("| --- | --- | --- | --- | --- | --- | --- |")
    for action in LABELS:
        if action not in estimates:
            continue
        entry = estimates[action]
        say(
            f"| {LABELS[action]} | {entry['count']:,} | {entry['cpu_ms']:.2f} ms | "
            f"{entry['wakeups']:.1f} | {entry['bytes_written'] / 1024:.1f} KiB | "
            f"{figure(entry['mj'], 'mJ', 3)} | {percent(entry['mj'] * 1000, model):.4f}% |"
        )
    say("")
    unsampled = {action: entry["unsampled"] for action, entry in (actions or estimates).items() if entry["unsampled"]}
    if unsampled:
        say(
            "Some stretches fell outside the samples and are left out: "
            + ", ".join(f"{action} ({count})" for action, count in unsampled.items())
            + "."
        )
        say("")
    if host_energy:
        say(
            "macOS also reported its own energy estimate for the process, for the "
            "Mac's processor rather than a phone's: "
            + ", ".join(
                f"{LABELS.get(action, action).lower()} {figure(entry['host_mj'], 'mJ', 3)}"
                for action, entry in estimates.items()
                if entry["host_mj"]
            )
            + "."
        )
        say("")
    say("<details><summary>How the estimate is made</summary>")
    say("")
    power = model["power"]
    say(f"- Processor: {power['processor_watts']} W while busy. {power['processor_note']}")
    say(f"- Wake-ups: {power['millijoules_per_wakeup']} mJ each. {power['wakeup_note']}")
    say(f"- Storage: {power['millijoules_per_mib_written']} mJ per MiB written. {power['storage_note']}")
    say(f"- The day: {model['day']['note']}")
    say(
        "- The simulator runs on the Mac's processor, which is faster than most "
        "phones', so processor time here is a lower bound. The figures are for "
        "comparing changes run to run, and for spotting an action whose cost jumps."
    )
    say("")
    say("</details>")
    return "\n".join(out)


def main():
    marks_path, samples_path, model_path = sys.argv[1:4]
    energy_path = sys.argv[4] if len(sys.argv) > 4 else None
    with open(model_path) as handle:
        model = json.load(handle)
    try:
        marks = read_marks(marks_path)
    except OSError:
        marks = []
    samples = read_samples(samples_path)
    actions = attribute(marks, samples)
    estimates = estimate(actions, model)
    host_energy = any(sample.get("energy_nj") for sample in samples)
    print(report(estimates, model, host_energy, actions))
    if energy_path:
        rows, missing = day(estimates, model)
        running_actions = set(model["day"].get("running", []))
        with open(energy_path, "w") as handle:
            json.dump(
                {
                    "actions": estimates,
                    "day_percent": percent(sum(energy for _, _, energy in rows), model),
                    "running_day_percent": percent(
                        sum(energy for action, _, energy in rows if action in running_actions), model
                    ),
                    "day_missing": missing,
                    "samples": len(samples),
                },
                handle,
                indent=2,
            )


if __name__ == "__main__":
    main()
