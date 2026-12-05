"""Tests for scripts/local-workspace-energy.py: run with
`python3 -m unittest discover -s scripts -p 'test_*.py'`."""

import importlib.util
import json
import os
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("energy", os.path.join(HERE, "local-workspace-energy.py"))
energy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(energy)

with open(os.path.join(HERE, "battery-model.json")) as handle:
    MODEL = json.load(handle)

SECOND = 1_000_000_000


def sample(t, cpu_ms, wakeups=0, written=0, energy_nj=0):
    return {"t_ns": t, "cpu_ns": cpu_ms * 1_000_000, "wakeups": wakeups, "bytes_written": written, "energy_nj": energy_nj}


class Attribution(unittest.TestCase):
    def test_counters_are_read_between_the_samples_either_side(self):
        samples = [sample(0, 0, 0), sample(SECOND, 100, 10)]
        actions = energy.attribute([("create", 10, SECOND // 4, 3 * SECOND // 4)], samples)
        self.assertEqual(actions["create"]["count"], 10)
        self.assertAlmostEqual(actions["create"]["cpu_ns"], 50 * 1_000_000)
        self.assertAlmostEqual(actions["create"]["wakeups"], 5)
        self.assertAlmostEqual(actions["create"]["seconds"], 0.5)

    def test_stretches_of_one_action_are_summed(self):
        samples = [sample(0, 0), sample(SECOND, 100), sample(2 * SECOND, 100), sample(3 * SECOND, 400)]
        marks = [("create", 1000, 0, SECOND), ("read_one", 100, SECOND, 2 * SECOND), ("create", 500, 2 * SECOND, 3 * SECOND)]
        actions = energy.attribute(marks, samples)
        self.assertEqual(actions["create"]["count"], 1500)
        self.assertAlmostEqual(actions["create"]["cpu_ns"], 400 * 1_000_000)
        self.assertAlmostEqual(actions["read_one"]["cpu_ns"], 0)

    def test_stretches_outside_the_samples_are_left_out_and_counted(self):
        samples = [sample(SECOND, 0), sample(2 * SECOND, 100)]
        actions = energy.attribute([("create_workspace", 1, 0, SECOND // 2), ("define", 1, SECOND, 2 * SECOND)], samples)
        self.assertEqual(actions["create_workspace"]["count"], 0)
        self.assertEqual(actions["create_workspace"]["unsampled"], 1)
        self.assertEqual(actions["define"]["count"], 1)

    def test_a_counter_that_goes_backwards_never_gives_negative_energy(self):
        samples = [sample(0, 100), sample(SECOND, 50)]
        actions = energy.attribute([("edit", 1, 0, SECOND)], samples)
        self.assertEqual(actions["edit"]["cpu_ns"], 0)


class Reading(unittest.TestCase):
    def test_malformed_lines_are_skipped(self):
        import tempfile

        with tempfile.TemporaryDirectory() as directory:
            marks = os.path.join(directory, "marks.txt")
            samples = os.path.join(directory, "samples.jsonl")
            with open(marks, "w") as handle:
                handle.write("create 10 0 100\ncreate ten 0 100\nbroken\n")
            with open(samples, "w") as handle:
                handle.write('{"t_ns": 0, "cpu_ns": 0}\nnot json\n{"cpu_ns": 5}\n[1]\n')
            self.assertEqual(energy.read_marks(marks), [("create", 10, 0, 100)])
            self.assertEqual(energy.read_samples(samples), [{"t_ns": 0, "cpu_ns": 0}])


class Model(unittest.TestCase):
    def test_energy_adds_processor_wakeups_and_storage(self):
        actions = {"create": {"count": 2, "seconds": 0.01, "unsampled": 0, "cpu_ns": 4_000_000, "wakeups": 4, "bytes_written": 2 * 1024 * 1024, "energy_nj": 0}}
        model = {**MODEL, "power": {**MODEL["power"], "processor_watts": 1.0, "millijoules_per_wakeup": 0.5, "millijoules_per_mib_written": 3.0}}
        estimate = energy.estimate(actions, model)["create"]
        # 2 ms at 1 W, 2 wake-ups at 0.5 mJ, 1 MiB at 3 mJ: per action.
        self.assertAlmostEqual(estimate["processor_mj"], 2.0)
        self.assertAlmostEqual(estimate["wakeup_mj"], 1.0)
        self.assertAlmostEqual(estimate["storage_mj"], 3.0)
        self.assertAlmostEqual(estimate["mj"], 6.0)

    def test_percent_of_the_battery(self):
        joules = MODEL["battery"]["milliamp_hours"] / 1000 * 3600 * MODEL["battery"]["volts"]
        self.assertAlmostEqual(energy.percent(joules * 1000, MODEL), 100.0)

    def test_the_day_names_actions_it_could_not_cost(self):
        rows, missing = energy.day({"create": {"mj": 1.0}}, MODEL)
        self.assertEqual(rows, [("create", MODEL["day"]["actions"]["create"], MODEL["day"]["actions"]["create"] * 1.0)])
        self.assertIn("idle_second", missing)

    def test_every_day_action_is_one_the_measurement_marks(self):
        self.assertLessEqual(set(MODEL["day"]["actions"]), set(energy.LABELS))


class Report(unittest.TestCase):
    def test_over_budget_is_flagged(self):
        estimates = {action: {"count": 1, "unsampled": 0, "ms": 1, "cpu_ms": 1, "wakeups": 1, "bytes_written": 0, "mj": 0.001, "host_mj": 0} for action in MODEL["day"]["actions"]}
        def row(text, start):
            return next(line for line in text.split("\n") if line.startswith(start))

        text = energy.report(estimates, MODEL, False)
        self.assertIn("✅", row(text, "| A busy day in all"))
        self.assertIn("✅", row(text, "| A day running it"))
        self.assertIn("✅", row(text, "| An hour open"))
        estimates["idle_second"]["mj"] = 1000.0
        text = energy.report(estimates, MODEL, False)
        self.assertIn("⚠️", row(text, "| A busy day in all"))
        self.assertIn("⚠️", row(text, "| A day running it"))
        self.assertIn("⚠️", row(text, "| An hour open"))

    def test_running_and_using_are_costed_apart(self):
        estimates = {action: {"count": 1, "unsampled": 0, "ms": 1, "cpu_ms": 1, "wakeups": 1, "bytes_written": 0, "mj": 0.0, "host_mj": 0} for action in MODEL["day"]["actions"]}
        # Only locking costs anything: the running cost holds it all, and
        # using the workspace nothing.
        estimates["lock_and_unlock"]["mj"] = 10_000.0
        text = energy.report(estimates, MODEL, False)
        lines = text.split("\n")
        running = next(line for line in lines if line.startswith("| A day running it"))
        using = next(line for line in lines if " actions: saves" in line)
        locks = MODEL["day"]["actions"]["lock_and_unlock"]
        self.assertIn(f"{energy.percent(10_000.0 * locks, MODEL):.3f}%", running)
        self.assertIn("0.000%", using)

    def test_running_actions_are_ones_the_day_counts(self):
        self.assertLessEqual(set(MODEL["day"]["running"]), set(MODEL["day"]["actions"]))

    def test_an_action_that_was_never_sampled_is_named(self):
        samples = [sample(SECOND, 0), sample(2 * SECOND, 100)]
        actions = energy.attribute([("create_workspace", 1, 0, SECOND // 2), ("define", 1, SECOND, 2 * SECOND)], samples)
        text = energy.report(energy.estimate(actions, MODEL), MODEL, False, actions)
        self.assertIn("create_workspace (1)", text)

    def test_no_samples_says_so(self):
        self.assertIn("No action was sampled", energy.report({}, MODEL, False))


if __name__ == "__main__":
    unittest.main()
