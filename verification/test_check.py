"""Fast checks of failure detection. The full check.py run exercises both real tools."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import check
import toolchain

CASES = {c.name: c for c in check.CASES}
HEADER = """Finished computing initial states: 1 distinct state generated
The depth of the complete state graph search is 9.
"""
GOOD = HEADER + """Model checking completed. No error has been found.
61 states generated, 27 distinct states found, 0 states left on queue.
Finished checking temporal properties
"""


class Evidence(unittest.TestCase):
    def test_missing_declarations_and_unexpected_axioms(self):
        name = "Attachments.allTraces"
        for report in ("", f"'{name}' depends on axioms: [propext, sorryAx]",
                       f"'{name}' depends on axioms: [customAssumption]"):
            with self.subTest(report=report), self.assertRaises(ValueError):
                check.audit(report, [name])

    def test_exit_zero_is_not_enough(self):
        self.assertEqual(check.validate(CASES["download"], GOOD), "download")
        for output in ("", HEADER, GOOD.replace("27 distinct", "1 distinct"),
                       GOOD.replace("0 states left", "1 states left"),
                       GOOD.replace("Finished checking temporal properties", "")):
            with self.subTest(output=output), self.assertRaises(ValueError):
                check.validate(CASES["download"], output)

    def test_any_failure_is_not_a_counterexample(self):
        with self.assertRaises(ValueError):
            check.execute([sys.executable, "-B", "-c", "raise SystemExit(150)"], check.HERE, 12)
        with self.assertRaises(ValueError):
            check.validate(CASES["late-copy"], HEADER + "Error: Deadlock reached.\nState 2:")
        with self.assertRaises(ValueError):
            check.validate(CASES["late-copy"], HEADER +
                           "Invariant NoRestoredTail is violated.\nState 2: <Restore ...>")

    def test_reading_needs_the_specific_wait_cycle_and_position_overwrite(self):
        cycle = HEADER + """Error: Deadlock reached.
State 1: <Initial predicate>
State 2: <Acquire("scroll")>
State 3: <Acquire("receipt")>
held = [scroll |-> {"READER"}, receipt |-> {"LINK"}]
"""
        stale = HEADER + """Error: Invariant FinalPosition is violated.
State 1: <Initial predicate>
State 2: <Work("scroll")>
position = "scroll"
State 3: <Release("scroll")>
State 4: <Work("receipt")>
saved = "receipt"
State 5: <Work("scroll")>
position = "receipt"
saved = "scroll"
"""
        for name, trace, wrong in (
            ("lock-cycle", cycle, cycle.replace("READER", "LINK")),
            ("stale-save", stale, stale.replace('saved = "scroll"', 'saved = "receipt"')),
        ):
            self.assertEqual(check.validate(CASES[name], trace), name)
            with self.subTest(name=name), self.assertRaises(ValueError):
                check.validate(CASES[name], wrong)

    def test_skipped_tool_or_model_fails(self):
        for proofs, retention, dispatch, case in (
            (None, 15, 9, None), (31, None, 9, None), (31, 15, None, None), (31, 15, 9, "download")
        ):
            with (patch.object(sys, "argv", ["check.py"]),
                  patch("builtins.print"),
                  patch.object(check.shutil, "which", return_value="java"),
                  patch.object(check, "prepare", return_value="lean"),
                  patch.object(check, "prove", return_value=proofs),
                  patch.object(check, "prove_retention", return_value=retention),
                  patch.object(check, "prove_dispatch", return_value=dispatch),
                  patch.object(check, "check_model",
                               side_effect=lambda c, *_: None if c.name == case else c.name),
                  self.assertRaises(ValueError)):
                check.main()

    def test_missing_manuscript_counterexample_fails(self):
        names = check.RETENTION_PROOFS + check.RETENTION_EXAMPLES
        for missing in ("rewindV1", "widerAccess"):
            report = "".join(f"'Retention.{n}' does not depend on any axioms\n"
                             for n in names if n != missing)
            with (self.subTest(missing=missing), tempfile.TemporaryDirectory() as directory,
                  patch.object(check, "execute", return_value=report),
                  self.assertRaisesRegex(ValueError, "Lean declarations")):
                check.prove_retention("lean", Path(directory))

    def test_missing_or_duplicated_dispatch_evidence_fails(self):
        names = check.DISPATCH_PROOFS + check.DISPATCH_EXAMPLES
        for missing in ("sealedTurn", "needsReceipt", "noRetry", "withoutReceipt"):
            report = "".join(f"'Dispatch.{n}' does not depend on any axioms\n"
                             for n in names if n != missing)
            with (self.subTest(missing=missing), tempfile.TemporaryDirectory() as directory,
                  patch.object(check, "execute", return_value=report),
                  self.assertRaisesRegex(ValueError, "Lean declarations")):
                check.prove_dispatch("lean", Path(directory))
        with (patch.object(check, "DISPATCH_PROOFS", ["once"] * 4),
              self.assertRaisesRegex(ValueError, "manifest")):
            check.prove_dispatch("lean", None)

    def test_wrong_digest_fails_before_execution(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / toolchain.JAR
            archive.write_bytes(b"not a release")
            with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                toolchain.verify(archive)


if __name__ == "__main__":
    unittest.main()
