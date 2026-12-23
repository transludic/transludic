"""Regression checks for the expanded benchmark protocol."""

import math
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import rank


class ScoreTests(unittest.TestCase):
    def test_changed_corpus(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(rank, "HERE", Path(tmp)):
            source = rank.ROOT / "43376d971-expanded" / "samples.tsv"
            (rank.HERE / "samples.tsv").write_bytes(source.read_bytes())
            rank.main()
            skipped = {row["id"] for row in rank.read("shortcuts.tsv")}
            self.assertEqual(skipped, set(rank.SHORTCUTS))
            self.assertEqual(5, len(skipped))
            self.assertFalse(any(r["id"] in skipped for r in rank.read("programs.tsv")))
            for row in rank.read("strings.tsv"):
                self.assertEqual(row["weight"], "3")
                if row["id"] == "Strings__gawk":
                    self.assertEqual(row["reference"], "vc71")
            for ref in rank.REFS:
                rows = [r for r in rank.read("programs.tsv")
                        if r["reference"] == ref and r["view"] == "ranked"
                        and r["id"] != "qbench_asm"
                        and (ref != "clang" or (r["clang_output_vs_pe"] == "yes"
                                                and r["id"] != "BenchmarkGame__partialsums"))]
                scores = next(r for r in rank.read("scores.tsv")
                              if r["reference"] == ref and r["view"] == "matched")
                n = 10 if ref == "vc71" else 9
                self.assertEqual(n, sum(r["id"].startswith("Strings__") for r in rows))
                values = []
                for row in rows:
                    count = 20 if row["id"] in rank.ENGINES else 3 if row["id"].startswith("Strings__") else 1
                    ratio = float(row["ir_cycles"]) / float(row["ref_cycles"])
                    if ref == "clang":
                        ratio = max(1.0, ratio)
                    values.extend([ratio] * count)
                self.assertEqual(len(values), int(scores["weight"]))
                self.assertAlmostEqual(sum(values) / len(values), float(scores["AM"]))
                self.assertAlmostEqual(math.exp(sum(map(math.log, values)) / len(values)),
                                       float(scores["GM"]))

    def test_reject_original_quake_replay(self):
        with patch.object(rank, "read", return_value=[{"id": "q3", "hash_every": "1"}]):
            with self.assertRaisesRegex(ValueError, "hash-every"):
                rank.samples()

    def test_add_programs_at_fixed_revision(self):
        base = rank.ROOT / "43376d971-expanded"
        with tempfile.TemporaryDirectory() as tmp, patch.object(rank, "HERE", Path(tmp)):
            for name in ("samples.tsv", "coverage.tsv"):
                (rank.HERE / name).write_bytes((rank.ROOT / "bench-cats" / name).read_bytes())
            rank.main(base=base)
            def scores(path):
                return {(x["reference"], x["view"]): x for x in rank.read(path)}

            full = scores("extension-scores.tsv")
            filtered = scores("all-lowered.tsv")
            for ref in rank.REFS:
                before = full[ref, "prior corpus"]
                added = full[ref, "added at base"]
                combined = full[ref, "combined at base"]
                self.assertEqual(added["weight"], "8")
                w = int(before["weight"])
                self.assertEqual(int(combined["weight"]), w + 8)
                self.assertAlmostEqual(float(combined["AM"]),
                    (w * float(before["AM"]) + 8 * float(added["AM"])) / (w + 8))
                self.assertAlmostEqual(float(combined["GM"]), math.exp(
                    (w * math.log(float(before["GM"])) + 8 * math.log(float(added["GM"]))) / (w + 8)))
                self.assertEqual(filtered[ref, "added at tip"]["programs"], "7")

            # Three weighted strings or engines on the prior VC side, plus Bullet.
            self.assertEqual(filtered["vc71", "combined at base"]["weight"], "175")
            self.assertEqual(filtered["rust", "combined at base"]["weight"], "176")
            self.assertEqual(filtered["clang", "combined at base"]["weight"], "115")
            self.assertNotIn(("clang32", "combined at base"), full)
            self.assertEqual(full["previous", "added at tip"]["programs"], "8")

            samples = rank.samples()
            samples["Cats__jpeg", "previous"][0]["revision"] = "different"
            with self.assertRaisesRegex(ValueError, "different IR revisions"):
                rank.extension(base, samples, [])
            del samples["Cats__jpeg", "previous"]
            with self.assertRaisesRegex(ValueError, "Missing previous measurement"):
                rank.extension(base, samples, [])


if __name__ == "__main__":
    unittest.main()
