"""Run all proofs, bounded checks and required counterexamples. No optional tests."""

import argparse
from dataclasses import dataclass
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

from toolchain import JAR, LEAN, TLC, prepare

HERE = Path(__file__).resolve().parent
THEOREMS = """
validStep allTraces purgeFinal rejectLate privateDraft oldTicket revokedStaysClosed
restoreNoAuthority rejectWrongSession copyPolicy liveUpload
""".split()
EXAMPLES = """
firstChunk wrongOffset otherAsset otherRoom wrongPeer foreignResume resumeOwner
staleEpoch badTail lateAfterDelete draftReadable privateOwner sentShared revokeNow
durablePaths draftsExcluded missingParent queuedKept restoredTwice noRestoreLogin
""".split()
RETENTION_PROOFS = "saved editorsAfter oldRoles lastEditor isolated discardExactly".split()
RETENTION_EXAMPLES = """
contributor dissolved transferred privateCopy blocked refused confirmed rewindV1 widerAccess
""".split()
DISPATCH_PROOFS = "once sealedTurn commitGuard needsReceipt".split()
DISPATCH_EXAMPLES = "noRetry withoutReceipt replay differentJob freshTurn".split()
LEAN_FLAGS = ("-j2", "-t0", "-DwarningAsError=true")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def execute(args, cwd, expected=0):
    result = subprocess.run(
        args, cwd=cwd, env={**os.environ, "LEAN_PATH": str(cwd)}, text=True,
        encoding="utf-8", errors="replace", stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, timeout=120,
    )
    require(result.returncode == expected,
            f"{args[-1]}: expected exit {expected}, got {result.returncode}\n{result.stdout}")
    return result.stdout


def audit(output, names):
    rows = re.findall(
        r"^'([^']+)' (?:does not depend on any axioms|depends on axioms: \[([^\]]*)\])$",
        output, re.M,
    )
    require([name for name, _ in rows] == names, f"Missing or unexpected Lean declarations\n{output}")
    for name, deps in rows:
        used = {word.strip() for word in deps.split(",") if word.strip()}
        require(used <= {"propext", "Quot.sound"}, f"Unexpected axioms in {name}: {deps}")


def copy_lean(root, filename):
    text = (HERE / filename).read_text(encoding="utf-8")
    require(not re.search(r"\b(?:sorry|admit|native_decide|axiom|sorryAx)\b", text),
            f"Unchecked proof or postulate in {filename}")
    (root / filename).write_text(text, encoding="utf-8")


def check_declarations(lean, root, filename, names):
    copy_lean(root, filename)
    with (root / filename).open("a", encoding="utf-8") as out:
        for name in names:
            out.write(f"\n#print axioms {name}\n")
    audit(execute([lean, *LEAN_FLAGS, filename], root), names)


def prove(lean, root):
    require(execute([lean, "--short-version"], root).strip() == LEAN, "Wrong Lean version")
    names = ["Attachments." + n for n in THEOREMS] + ["Checks." + n for n in EXAMPLES]
    copy_lean(root, "Attachments.lean")
    execute([lean, *LEAN_FLAGS, "-o", "Attachments.olean", "Attachments.lean"], root)
    require((root / "Attachments.olean").is_file(), "No Lean module was built")
    check_declarations(lean, root, "Examples.lean", names)
    print(f"Lean {LEAN}: {len(THEOREMS)} proofs and {len(EXAMPLES)} examples checked", flush=True)
    return len(names)


def prove_module(lean, root, module, label, proofs, examples, counts):
    names = [f"{module}.{n}" for n in proofs + examples]
    require((len(proofs), len(examples)) == counts and len(set(names)) == sum(counts),
            f"Incomplete {label} manifest")
    check_declarations(lean, root, module + ".lean", names)
    print(f"Lean {LEAN}: {label}, {len(proofs)} proofs and {len(examples)} examples checked", flush=True)
    return len(names)


def prove_retention(lean, root):
    return prove_module(lean, root, "Retention", "manuscript retention",
                        RETENTION_PROOFS, RETENTION_EXAMPLES, (6, 9))


def prove_dispatch(lean, root):
    return prove_module(lean, root, "Dispatch", "remote dispatch",
                        DISPATCH_PROOFS, DISPATCH_EXAMPLES, (4, 5))


@dataclass(frozen=True)
class Case:
    name: str
    model: str
    config: str
    # Counts for an exhausted graph. Violations require a specific exit and witness instead.
    counts: tuple[int, int] | None = None
    code: int = 0
    witness: tuple[str, ...] = ()


def upload(invariants, *, append=False, old_filter=False, foreign=False, debris=False):
    return f"""INIT Init
NEXT Next
CONSTANTS
 OldAppend = {str(append).upper()}
 OldFilter = {str(old_filter).upper()}
 ForeignResume = {str(foreign).upper()}
 SeedOrphan = {str(debris).upper()}
INVARIANTS {invariants}
"""


def reading(*, inverted=False, early_release=False):
    config = (
        "SPECIFICATION Spec\n"
        f"CONSTANTS Inverted = {str(inverted).upper()} EarlyRelease = {str(early_release).upper()}\n"
        "INVARIANTS Exclusive"
    )
    # In negative runs allow the wrong guard layout to reach its actual failure.
    if inverted:
        return config
    if early_release:
        return config + " FinalPosition"
    return config + " GuardLayout FinalPosition\nPROPERTY Progress"


DOWNLOAD = """SPECIFICATION Spec
INVARIANT Bounded
PROPERTY Responsive
CONSTANTS Capacity = 2
 Inline = """
LATE = ("<Head ", "<Trash ", "<OpenTrash ", "<Purge ", "<Tail ", 'progress = "lateAck"')
CASES = (
    Case("late-copy", "Upload", upload("NoRestoredTail", append=True, old_filter=True),
         code=12, witness=("Invariant NoRestoredTail is violated", *LATE,
                           "<Commit ", 'progress = "failed"', "<Backup ", r'backup = \{[^}]*"tail"',
                           "<Restore ", r'restored = \{[^}]*"tail"')),
    Case("late-row", "Upload", upload("NoOrphans", append=True),
         code=12, witness=("Invariant NoOrphans is violated", *LATE, 'phase = "absent"')),
    Case("late-ack", "Upload", upload("NoLateAck", append=True),
         code=12, witness=("Invariant NoLateAck is violated", *LATE)),
    Case("dirty-copy", "Upload", upload("BackupExact", old_filter=True, debris=True),
         code=12, witness=("Invariant BackupExact is violated", "<Backup ", r'backup = \{[^}]*"orphan"')),
    Case("wrong-device", "Upload", upload("OwnerOnly", foreign=True),
         code=12, witness=("Invariant OwnerOnly is violated", "<Disconnect ", r'<Resume\("B"\)', 'slot = "B"')),
    Case("lock-cycle", "Reading", reading(inverted=True), code=11,
         witness=("Deadlock reached", "<Acquire", "<Acquire")),
    Case("stale-save", "Reading", reading(early_release=True), code=12,
         witness=("Invariant FinalPosition is violated", 'position = "scroll"',
                  r'<Release\("scroll"\)', 'saved = "receipt"', r'<Work\("scroll"\)')),
    Case("blocked-loop", "Download", DOWNLOAD + "TRUE", code=13,
         witness=("Temporal property Responsive was violated", "<Ask ", r'query = "pending"',
                  "Stuttering")),
    Case("upload", "Upload",
         upload("NoOrphans NoLateAck OwnerOnly BackupExact RestoreExact EveryCut", debris=True),
         (30, 23)),
    Case("reading", "Reading", reading(), (45, 37)),
    Case("download", "Download", DOWNLOAD + "FALSE", (61, 27)),
)


def validate(case, output):
    require("Finished computing initial states:" in output, "No initial state check")
    require("The depth of the complete state graph search is" in output, "No state search")
    if case.code:
        require(case.witness and "State 2:" in output, "No counterexample")
        remaining = output
        for pattern in case.witness:
            match = re.search(pattern, remaining)
            require(match, f"Missing counterexample step {pattern}")
            remaining = remaining[match.end():]
        states = re.split(r"^State \d+:", output, flags=re.M)[1:]
        require(len(states) >= 2, "Incomplete state trace")
        if case.name == "lock-cycle":
            require('scroll |-> {"READER"}' in states[-1] and 'receipt |-> {"LINK"}' in states[-1],
                    "Expected scroll to hold READER and receipt to hold LINK")
        if case.name == "stale-save":
            require('position = "receipt"' in states[-1] and 'saved = "scroll"' in states[-1],
                    "Expected the stale scroll to overwrite the newer receipt")
        if case.name == "blocked-loop":
            last = states[-2]
            require('query = "pending"' in last and "queued = 2" in last and "sent = 2" in last,
                    "Expected the stalled query with a full output queue")
    else:
        require("Model checking completed. No error has been found." in output, "No completion")
        require("Error:" not in output and case.counts is not None, "Unexpected TLC error")
        generated, distinct = case.counts
        stats = f"{generated} states generated, {distinct} distinct states found, 0 states left on queue."
        require(stats in output.splitlines(), f"Expected exhaustive search: {stats}")
        if case.model in ("Reading", "Download"):
            require("Finished checking temporal properties" in output, "No liveness check")
    return case.name


def check_model(case, java, root, traces):
    work = root / case.name
    work.mkdir()
    filename = case.model + ".tla"
    shutil.copyfile(HERE / filename, work / filename)
    (work / "Check.cfg").write_text(case.config + "\n", encoding="utf-8")
    output = execute([
        java, "-XX:+UseParallelGC", "-Xmx256m", "-Djava.io.tmpdir=.", "-cp", "../" + JAR,
        "tlc2.TLC", "-workers", "1", "-fp", "0", "-seed", "19", "-noGenerateSpecTE",
        "-config", "Check.cfg", case.model,
    ], work, case.code)
    try:
        checked = validate(case, output)
    except ValueError as exc:
        raise ValueError(f"{case.name}: {exc}\n{output}") from exc
    if case.code:
        print(f"TLC {case.name}: expected {case.witness[0]}", flush=True)
        if traces:
            print(output[output.index("State 1:"):])
    else:
        print(f"TLC {case.name}: {case.counts[1]} distinct states, queue exhausted", flush=True)
    return checked


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archives", type=Path, help="directory with official Lean archive and jar (offline)")
    parser.add_argument("--traces", action="store_true", help="show all expected counterexamples")
    args = parser.parse_args()
    java = os.environ.get("JAVA", "java")
    require(shutil.which(java), "Java runtime required")
    require(len(THEOREMS) == 11 and len(EXAMPLES) == 20, "Incomplete Lean manifest")
    require(len(CASES) == 11 and sum(bool(c.code) for c in CASES) == 8, "Incomplete TLC manifest")
    with tempfile.TemporaryDirectory(prefix="pa-verify-") as tmp:
        root = Path(tmp).resolve()
        lean = prepare(root, args.archives)
        print(f"Verified Lean {LEAN} and TLC {TLC} release digests", flush=True)
        require(prove(lean, root) == 31, "Incomplete Lean run")
        require(prove_retention(lean, root) == 15, "Incomplete manuscript run")
        require(prove_dispatch(lean, root) == 9, "Incomplete remote dispatch run")
        done = {check_model(case, java, root, args.traces) for case in CASES}
        require(done == {case.name for case in CASES} and len(done) == 11, "Incomplete TLC run")
    print("PASS: proofs, examples, 8 counterexamples and 3 exhaustive models")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError, tarfile.TarError, zipfile.BadZipFile) as exc:
        sys.exit(f"FAIL: {exc}")
