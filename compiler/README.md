# LO compiler

**Team:** Group 6 — Neha Reddy, Sarthak Dayal, Jay Shim, Rahik Sikder
**Toolchain language:** Rust

One binary, `lo-compiler`, with four back ends over a shared front end (lexer,
parser, type checker, I/O-preamble injection):

| Mode | Back end | Output |
|---|---|---|
| `--check` | front end only | nothing; exit 0 or 1 |
| `--run` | tree-walking interpreter | program's stdout; exit status is `main`'s return value or the abort code |
| `--emit-wasm` / `--compile` | P1 WASM emitter | LLVM WASM assembly / linked `.wasm` |
| `--dump-ir` / `--emit-asm` / `--native` | P2 native pipeline | verified IR / x86-64 assembly / linked executable |

The native pipeline lowers the typed AST to a TAC-style IR (with explicit GC roots in
shadow-stack frame slots), verifies it, selects x86-64 instructions, allocates
registers (linear scan by default, spill-everything as a fallback), and emits
GNU assembler text. See [`../design_doc/p2-design.pdf`](../design_doc/p2-design.pdf)
for the design note and [`../planning/wasm-production-index.md`](../planning/wasm-production-index.md)
for the P1 WASM emitter.

## Building

From the repository root, inside the course container (x86-64 Linux; on ARM Macs
that is the Rosetta-accelerated amd64 image). Required: Rust/cargo with the
`wasm32-unknown-unknown` target, `as` and `gcc` (native linking), `llvm-mc`,
`wasm-ld`, and the course `wasmrun` (WASM mode only).

```sh
source p2-grading-contract.sh
lo-build        # builds compiler/ and the Rust runtime (native .a and wasm32 .a)
```

`lo-build` leaves the compiler at `compiler/target/release/lo-compiler` and the
native runtime at `rust/target/release/liblo_runtime.a`.

## Running

### Native (Project 2)

```sh
lo-emit-asm prog.lo                       # assembly on stdout
lo-dump-ir  prog.lo                       # verified IR for every function on stdout
```

or, directly:

```sh
lo-compiler --dump-ir  FILE.lo
lo-compiler --emit-asm FILE.lo [OUT.s]    # stdout if OUT.s is omitted
lo-compiler --native   FILE.lo OUTPUT [--runtime LIB.a]
./OUTPUT                                  # stdin/stdout/exit status are the program's
```

- `--native` assembles with `as` and links statically with `gcc` against the
  runtime archive given by `--runtime` or `$LO_RUNTIME` (the `lo-*` shell
  functions default `LO_RUNTIME` to `rust/target/release/liblo_runtime.a`).
- `--spill-all` or `--linear-scan` (default) may be appended to any native mode
  to choose the register allocator. Spill-all is kept as a differential-testing
  oracle for the allocator.

### WASM and interpreter (Project 1, still supported)

```sh
lo-check   prog.lo                        # exit 0 silently, or 1 with a diagnostic
lo-compile prog.lo /tmp/prog.wasm
lo-wasmrun /tmp/prog.wasm                 # stdin and exit status pass through
lo-compiler --run prog.lo                 # interpreter
```

`lo-compiler --emit-wasm prog.lo` prints the LLVM WASM assembly. `LLVM_MC`,
`WASM_LD`, and `LO_RUNTIME_ARCHIVE` override tool and archive paths for WASM mode.

### Debug information (Project 4 compiler support)

```sh
lo-compiler --native FILE.lo OUTPUT --runtime LIB.a -g
llvm-dwarfdump --verify OUTPUT
```

`-g` keeps named values in fixed stack homes and emits the LO reference chapter 9
DWARF 5 subset. `ir/debug_info.rs` preserves source types and declarations keyed
by symbols/registers; `codegen/dwarf.rs` emits the CU, types, functions, variables,
and global locations. It uses `Frame` for CFA-relative home offsets and the shared
class layout for field offsets. `String` has the reference's nominal 16-byte type;
inherited fields are represented through a parent DIE.

The line table and CFI accompany `.debug_info`/`.debug_abbrev`. Only the C `main`
wrapper is an external function in debug mode; LO methods keep their source names
in DWARF and mangled names in `.symtab`. `lo_entry` has no source-level DIE.

Under `-g`, named references in functions with calls use their GC root slots as
permanent homes. DWARF describes those same slots, so a suspended caller's
references remain current after moving GC. Other named values, including
references in leaf functions, retain fixed spill homes. Temporary references
still use the normal save/reload protocol around calls.

`--native -g` also needs binutils `objcopy`: it strips debug sections from a scratch
copy of the runtime archive, keeping Rust/std debug units out of the single LO CU.
The supplied archive and its symbols/CFI are preserved. If linking `--emit-asm -g`
output yourself, use `as --gdwarf-5`, a runtime copy made with
`objcopy --strip-debug LIB.a CLEAN.a`, and `gcc -Wl,--eh-frame-hdr -static`.
The default build keeps its existing allocation and emission behavior.

Compiler-side validation (Linux tools; no ptrace):

```sh
cargo build --manifest-path compiler/Cargo.toml
python3 scripts/test-debug-info.py --runtime rust/target/release/liblo_runtime.a
# Append valid .lo paths to verify a corpus with both allocators.
```

This checks assembled DWARF, linked single-CU output, GDB metadata reading, and
fixture execution parity. Live debugger commands still need the course's genuine
x86-64 host; Rosetta is sufficient only for these compiler/metadata checks.

## Testing

```sh
cargo test --release --manifest-path compiler/Cargo.toml
python3 scripts/test-conformance.py --suite ../lo-testing/ # WASM conformance
```

The conformance runner checks frontend acceptance, assembly, linking, and
execution through the course host, matching expected exit status, stdout bytes,
and abort-message substrings. Each run keeps `report.json` and per-stage
artifacts. LO-2's procedural grammar is outside this compiler's scope and is
not counted.

## Known failures

**Interpreter (`--run`) only:** very deep recursion (between 5,000 and 20,000
frames) overflows the interpreter's own stack. Native and WASM are unaffected.

## LO-5 incremental implementation

The remaining frontend work builds on `lo5/rahik-invoke`, which includes
`lo5/sarthak-allocation`. The planned follow-ups are:

1. **Reflection frontend:** parse and type-check `reflect`, `getfield`, and
   `setfield`; inject `ReflectInfo` only when referenced, with the ten query
   signatures from the specification. Implemented in the frontend PR.
2. **ReflectInfo execution (this PR):** native lowering and runtime query helpers,
   including metadata emission for programs that introspect without `invoke`.
   The hidden metadata pointer refers to static data, not the receiver, and
   must not be scanned as a GC root.
3. **Integration and examples:** integrate Jay's checked field-access helpers,
   validate all operations together under GC and debug builds, and add the
   serializer round trip with shared references and a cycle. Preserve existing
   native/WASM behavior for programs that do not use reflection.

`reflect` and all ten ReflectInfo queries now execute natively. `--check` also
accepts `getfield` and `setfield`, whose native compilation still fails with
`E_REFLECT_UNIMPLEMENTED` until the field-access PR lands. WASM and the interpreter
reject reflection with `E_REFLECT_UNSUPPORTED_TARGET`. Existing `allocate`,
`new_instance`, and `invoke` execution remains available.

See [LO-5 implementation status](../planning/lo-5-reflection/implementation-status.md)
for ownership, completed work, and the remaining integration tasks.

The revision decision is that **a null `invoke` receiver exits 102**, after
all operands have been evaluated. The invocation runtime and its existing side-effect-order test now use 102.
Other reflective validation failures retain 140. ReflectInfo query
calls on null use the ordinary null-method-call behavior (102).
