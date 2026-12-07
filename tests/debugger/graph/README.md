# Debugger graph snapshots

`snapshot EXPR` captures the graph reachable from a Live Oak object reference at a debugger stop. `diff` evaluates that expression at the current stop and prints the changed paths. Use the same root scope at both stops. The snapshot lives in the debugger and is cleared on `run` or process exit.

The engine walks each object once per capture. Repeated references point to the first path that reaches the object. Each capture resolves the root and follows its current references. Comparing paths and values keeps a GC relocation from appearing as a field edit. The snapshot is a structural comparison, so an equal object at the same path produces an equal snapshot.

DWARF locates the root. The native LO-5 class table describes the dynamic object's fields when records are available. The same walk uses DWARF member layouts for classes without those records. Both modes use the existing native `-g` debugger.

## Verify and measure

Build on x86-64 Linux with Rust, GNU binutils, GCC, and Python 3.10 or later. From the feature commit, create two scratch worktrees.

```sh
study=$(mktemp -d)
git worktree add --detach "$study/base" c09c9f740057c8baa00b17bf3feb530f21b74039
git worktree add --detach "$study/candidate" HEAD
for crate in compiler rust debugger; do
    cargo build --release --locked --manifest-path "$study/base/$crate/Cargo.toml"
done
cargo build --release --locked --manifest-path "$study/candidate/debugger/Cargo.toml"
python3 tests/debugger/graph/compare.py --build-root "$study" --results "$study/results"
```

Choose an available CPU with `--cpu` to pin the experiment. The runner verifies changed paths before it records a trial.

- `native_graph.lo` has a subclass, inheritance, shared references, and a cycle. A small heap with poisoning exercises relocation. The runner compares the object's reference across stops and checks the exact diff.
- The partial-DWARF control hides the dynamic subclass's lookup name in `.debug_info`. The root remains resolvable. The runner checks that `.text`, `.rodata`, and `.debug_line` match and that the LO-5-backed walk still reaches the subclass's fields.
- For timings, both snapshot variants use the same debugger binary and the same graph walk. The DWARF variant hides the `lo_reflect_classes` symbol from discovery. Ordinary `print` commands cover every object at both stops and the harness computes their diff.
- Deep chains and a balanced tree separate depth from object count. The results include wall time, transcript size, and the number of inspection commands.
