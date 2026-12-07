"""Compare repeated prints, one-pass DWARF snapshots and one-pass LO-5 snapshots."""
from argparse import ArgumentParser
from csv import DictWriter
from json import dumps
import os
from pathlib import Path
import platform
from random import Random
import re
import socket
from statistics import median
from subprocess import run
from tempfile import TemporaryDirectory
from time import perf_counter_ns


HERE = Path(__file__).resolve().parent
COMPILER = "compiler/target/release/lo-compiler"
RUNTIME = "rust/target/release/liblo_runtime.a"
DEBUGGER = "debugger/target/release/lo-debugger"


def checked(args, *, env=None):
    result = run(args, capture_output=True, text=True, encoding="utf-8", env=env, timeout=45)
    if result.returncode or result.stderr:
        raise RuntimeError(
            f"{args[0]} returned {result.returncode}\n{result.stderr}\n{result.stdout[:800]}"
        )
    return result.stdout


def compile_lo(builds, output, source_name, binary_name):
    source = HERE / source_name
    binary = output / binary_name
    checked([builds / "base" / COMPILER, "--native", source, binary,
             "--runtime", builds / "base" / RUNTIME, "--linear-scan", "-g"])
    return source, binary


def make_script(source, script, first, second):
    lines = source.read_text().splitlines()
    before = next(i for i, line in enumerate(lines, 1) if "// STOP_BEFORE" in line)
    after = next(i for i, line in enumerate(lines, 1) if "// STOP_AFTER" in line)
    script.write_text("\n".join([
        f"break {source.name}:{before}", f"break {source.name}:{after}",
        "run", *first, "continue", *second, "continue", "",
    ]))
    return script


def verify_stops(transcript):
    if (transcript.count("Hit breakpoint") != 2
            or "Debuggee exited with code 0" not in transcript):
        raise RuntimeError(f"Unexpected stop sequence\n{transcript[:1200]}")


CHANGE = re.compile(r"^(box[\w.]*): (.*?) → (.*)$")
PRINT = re.compile(
    r"^(box(?:\.(?:child|left|right))*) = (?:Link|Tree)@<heap> \((.*)\)$"
)


def read_diff(transcript, expected_objects):
    verify_stops(transcript)
    if f"Snapshot box: {expected_objects} objects," not in transcript:
        raise RuntimeError(f"Unexpected object count\n{transcript[:1200]}")
    changes = {}
    for line in transcript.splitlines():
        match = CHANGE.fullmatch(line)
        if match:
            path, before, after = match.groups()
            if path in changes:
                raise RuntimeError(f"Duplicate diff path {path}")
            changes[path] = (before, after)
    if f"Diff box: {len(changes)} changed paths" not in transcript:
        raise RuntimeError("Unexpected changed path count")
    return changes


def read_prints(transcript, expected_paths):
    verify_stops(transcript)
    captures = [{}, {}]
    seen = [set(), set()]
    capture = -1
    for line in transcript.splitlines():
        if line.startswith("Hit breakpoint "):
            capture += 1
        match = PRINT.fullmatch(line)
        if match:
            path, fields = match.groups()
            seen[capture].add(path)
            for field, value in (pair.split(" = ", 1) for pair in fields.split(", ")):
                captures[capture][f"{path}.{field}"] = value
    before, after = captures
    if any(paths != expected_paths for paths in seen) or before.keys() != after.keys():
        raise RuntimeError("The baseline print script did not cover the graph")
    return {key: (before[key], after[key]) for key in before if before[key] != after[key]}


def interval(values):
    rng = Random(61)
    bootstraps = sorted(median(rng.choices(values, k=len(values))) for _ in range(10000))
    return [median(values), bootstraps[249], bootstraps[9749]]


def paired_ratio(numerator, denominator):
    return interval([x / y for x, y in zip(numerator, denominator, strict=True)])


def section_bytes(binary, name):
    with TemporaryDirectory() as tmp:
        section = Path(tmp) / "section"
        checked(["objcopy", "--dump-section", f"{name}={section}", binary, Path(tmp) / "copy"])
        return section.read_bytes()


def dwarf_only(binary, target):
    # Static linking has resolved references in the program's code and data.
    # Hide only the symbol that the debugger uses to discover the table.
    checked(["objcopy", "--strip-symbol=lo_reflect_classes", binary, target])
    if "lo_reflect_classes" in checked(["nm", "--defined-only", target]):
        raise RuntimeError("The debugger can still discover the reflection table")
    verify_sections(binary, target)
    return target


def verify_sections(original, variant):
    for section in (".text", ".rodata", ".debug_line"):
        if section_bytes(original, section) != section_bytes(variant, section):
            raise RuntimeError(f"The control changed {section}")


def demonstrated_graph(builds, output):
    source, binary = compile_lo(builds, output, "native_graph.lo", "native_graph.bin")
    script = make_script(
        source, output / "native_graph.dbg",
        ["print box", "snapshot box"], ["diff"],
    )
    env = {**os.environ, "LO_HEAP_SIZE": "8192", "LO_GC_POISON": "1"}
    debugger = builds / "candidate" / DEBUGGER
    transcript = checked([debugger, "--batch", script, binary], env=env)
    expected = {
        "box.child.count": ("0", "6"),
        "box.child.label": ('"draft"', '"live"'),
        "box.child.ready": ("false", "true"),
        "box.count": ("1", "2"),
        "box.peer": ("alias box.child", "null"),
    }
    if read_diff(transcript, 2) != expected:
        raise RuntimeError(f"Unexpected cyclic demo diff\n{transcript}")
    (output / "native_graph.txt").write_text(transcript)

    moved = make_script(
        source, output / "gc_move.dbg",
        ["print (char*)box", "snapshot box"], ["print (char*)box", "diff"],
    )
    moved_transcript = checked([debugger, "--batch", moved, binary], env=env)
    old_addr, new_addr = re.findall(r"^\(char\*\)box = (0x[0-9a-f]+)$", moved_transcript, re.M)
    if old_addr == new_addr or read_diff(moved_transcript, 2) != expected:
        raise RuntimeError(f"Unexpected moving-GC test\n{moved_transcript}")
    print(transcript, end="")
    print("Verified that compaction moved box and the diff still reported exactly five changes.")

    # Remove the name the DWARF lookup needs for the dynamic subclass while
    # preserving the root variable, its frame information and the runtime class.
    info = section_bytes(binary, ".debug_info")
    name = b"Tagged\0"
    if name not in info:
        raise RuntimeError("The fixture has no inline Tagged debug name")
    debug_info = output / "partial.debug_info"
    debug_info.write_bytes(info.replace(name, b"Opaque\0"))
    partial = output / "partial.bin"
    checked(["objcopy", "--update-section", f".debug_info={debug_info}", binary, partial])
    verify_sections(binary, partial)
    p5_diff = read_diff(checked([debugger, "--batch", script, partial], env=env), 2)
    if p5_diff != expected:
        raise RuntimeError("Partial DWARF changed the reflection-backed diff")
    only_dwarf = dwarf_only(partial, output / "partial-dwarf.bin")
    failed = run([debugger, "--batch", script, only_dwarf], env=env,
                 capture_output=True, text=True, encoding="utf-8", timeout=45)
    if failed.returncode != 1 or "no DWARF type for dynamic class Tagged" not in failed.stderr:
        raise RuntimeError(f"Unexpected result for the partial DWARF control\n{failed.stderr}")
    print("Partial member info: LO-5 recovered all five changes. The DWARF control reported the missing subclass.")
    return {"moved_gc_changes": len(expected), "partial_dwarf_p5_changes": len(p5_diff),
            "partial_dwarf_error": failed.stderr.strip()}


def measure(args, builds, output, verification):
    env = {**os.environ, "LO_HEAP_SIZE": "65536"}
    env.pop("LO_GC_POISON", None)
    random = Random(611)
    rows, summary = [], []
    chains = [
        ("chain", ["box" + ".child" * depth for depth in range(count)])
        for count in (2, 32, 128)
    ]
    paths = ["box"]
    level = paths.copy()
    for _ in range(6):
        level = [f"{path}.{edge}" for path in level for edge in ("left", "right")]
        paths.extend(level)
    trees = [("tree", paths)]
    binaries = {
        shape: compile_lo(builds, output, f"{shape}.lo", f"{shape}.bin")
        for shape in ("chain", "tree")
    }
    dwarf_binaries = {
        shape: dwarf_only(binary, output / f"{shape}-dwarf.bin")
        for shape, (_, binary) in binaries.items()
    }
    for shape, paths in chains + trees:
        count = len(paths)
        source, binary = binaries[shape]
        workload = f"{shape}-{count}"
        prints = [f"print {path}" for path in paths]
        stock = make_script(source, output / f"stock-{workload}.dbg", prints, prints)
        snapshot = make_script(source, output / f"snapshot-{workload}.dbg", ["snapshot box"], ["diff"])
        stdin = output / f"size-{workload}.txt"
        stdin.write_text(f"{count}\n")
        expected = {
            "box.count": ("0", "6"),
            "box.child.ready": ("false", "true"),
            f"{paths[-1]}.count": (str(count - 1), "999"),
        }
        if shape == "tree":
            expected = {
                "box.count": ("1", "6"),
                "box.left.ready": ("false", "true"),
                "box.right.count": ("3", "999"),
            }
        expected_paths = set(paths)
        times = {"print": [], "dwarf": [], "p5": []}
        for trial in range(1, args.trials + 1):
            variants = [
                ("print", builds / "base" / DEBUGGER, stock, binary),
                ("dwarf", builds / "candidate" / DEBUGGER, snapshot, dwarf_binaries[shape]),
                ("p5", builds / "candidate" / DEBUGGER, snapshot, binary),
            ]
            random.shuffle(variants)
            for order, (kind, debugger, script, target) in enumerate(variants, 1):
                started = perf_counter_ns()
                transcript = checked(
                    [debugger, "--batch", script, "--stdin", stdin, target], env=env
                )
                batch_ns = perf_counter_ns() - started
                actual = (read_prints(transcript, expected_paths) if kind == "print"
                          else read_diff(transcript, count))
                workflow_ns = perf_counter_ns() - started
                if actual != expected:
                    raise RuntimeError(f"Unexpected {kind} diff for {count} objects: {actual}")
                times[kind].append(workflow_ns)
                rows.append({
                    "workload": workload,
                    "objects": count,
                    "trial": trial,
                    "order": order,
                    "variant": kind,
                    "inspection_commands": 2 * count if kind == "print" else 2,
                    "transcript_bytes": len(transcript.encode("utf-8")),
                    "batch_ns": batch_ns,
                    "workflow_ns": workflow_ns,
                })
        result = {
            "workload": workload,
            "objects": count,
            "trials": args.trials,
            "changes": len(expected),
            "print_commands": 2 * count,
            "snapshot_commands": 2,
            "print_ms": interval([n / 1e6 for n in times["print"]]),
            "dwarf_ms": interval([n / 1e6 for n in times["dwarf"]]),
            "p5_ms": interval([n / 1e6 for n in times["p5"]]),
            "dwarf_speedup": paired_ratio(times["print"], times["dwarf"]),
            "p5_speedup": paired_ratio(times["print"], times["p5"]),
            "p5_over_dwarf_time": paired_ratio(times["p5"], times["dwarf"]),
        }
        summary.append(result)
        print(f"{workload:10} | print {result['print_ms'][0]:6.2f} ms | "
              f"DWARF {result['dwarf_ms'][0]:6.2f} ms | "
              f"LO-5 {result['p5_ms'][0]:6.2f} ms")
    with (output / "timings.csv").open("w", newline="") as file:
        writer = DictWriter(file, fieldnames=rows[0].keys())
        writer.writeheader()
        writer.writerows(rows)
    cpu_model = next((line.split(":", 1)[1].strip()
                      for line in Path("/proc/cpuinfo").read_text().splitlines()
                      if line.startswith("model name")), platform.processor())
    (output / "summary.json").write_text(dumps({
        "host": socket.gethostname(), "cpu": cpu_model, "machine": platform.machine(),
        "kernel": platform.release(), "affinity": sorted(os.sched_getaffinity(0)),
        "verification": verification,
        "workloads": summary,
    }, indent=2) + "\n")


def main():
    cli = ArgumentParser(description=__doc__)
    cli.add_argument("--build-root", type=Path, required=True)
    cli.add_argument("--results", type=Path, required=True)
    cli.add_argument("--cpu", type=int)
    cli.add_argument("--trials", type=int, default=12)
    args = cli.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        cli.error("Native debugger measurement requires x86-64 Linux")
    if args.trials < 1:
        cli.error("--trials must be positive")
    if args.cpu is not None:
        os.sched_setaffinity(0, {args.cpu})
    build_root, output = args.build_root.resolve(), args.results.resolve()
    output.mkdir(parents=True, exist_ok=True)
    verification = demonstrated_graph(build_root, output)
    measure(args, build_root, output, verification)


if __name__ == "__main__":
    main()
