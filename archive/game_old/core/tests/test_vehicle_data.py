"""Data-tree validation: every vehicle + part file, every time.

Runs vehicle_validate.validate_all() over the real data/ tree and fails on
any error or warning. Adding a new vehicle or part automatically subjects
it to the full schema/ref/value/fitment battery — no per-file test needed.
"""

import unittest

from game.core.systems.vehicles.vehicle_validate import validate_all


class TestVehicleDataTree(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.report = validate_all()

    def test_tree_has_content(self):
        self.assertGreaterEqual(self.report["vehicles"], 1)
        self.assertGreaterEqual(self.report["parts"], 1)

    def test_zero_errors(self):
        self.assertEqual(
            self.report["errors"], [],
            msg="\n".join(
                f"{e['file']} [{e['id']}] {e['check']}: {e['message']}"
                for e in self.report["errors"][:20]))

    def test_zero_warnings(self):
        self.assertEqual(
            self.report["warnings"], [],
            msg="\n".join(
                f"{w['file']} [{w['id']}] {w['check']}: {w['message']}"
                for w in self.report["warnings"][:20]))


if __name__ == "__main__":
    unittest.main()
