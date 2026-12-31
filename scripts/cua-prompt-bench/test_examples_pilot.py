import unittest

import examples_pilot as pilot


class ExampleTests(unittest.TestCase):
    def test_only_system_prompt_changes(self):
        tasks = dict(pilot.pairs("base"))
        self.assertEqual(set(tasks), {"hard_compare_history_round", "pilot_describe", "pilot_save_error"})
        for arms in tasks.values():
            baseline, trial = arms["aipp"], arms["examples"]
            self.assertEqual(baseline[1:], trial[1:])
            self.assertEqual(trial[0]["content"], baseline[0]["content"] + pilot.EXAMPLES)
        self.assertEqual(len(tasks["pilot_describe"]["aipp"]), 2)
        failure = tasks["pilot_save_error"]["aipp"]
        self.assertEqual([m["role"] for m in failure],
                         ["system", "user", "assistant", "user", "assistant", "user"])
        self.assertIn("保存失败，网络已断开", failure[-1]["content"][0]["text"])

    def test_copying_example_answers_cannot_pass(self):
        answers = [s.removeprefix("正确：") for s in pilot.EXAMPLES.splitlines() if s.startswith("正确：")]
        cases = ["hard_compare_history_round", "pilot_describe", "pilot_save_error"]
        self.assertEqual(len(answers), len(cases))
        for cid, answer in zip(cases, answers):
            self.assertFalse(pilot.bench.grade(cid, answer, "windows", "stop")["passed"])
