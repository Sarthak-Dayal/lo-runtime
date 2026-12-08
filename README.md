# LO Runtime Skeletons

This is the runtime-skeleton mono-repo for **CS 378H — Compilers** (UT Austin,
Fall 2026). It provides three parallel implementations of the LO runtime — one
each in **Rust**, **Zig**, and **modern C++** — that share a single C ABI,
specified in [`runtime-abi.md`](runtime-abi.md). In the course's P3 project, each
team picks one skeleton, fills in the stubbed entry points (garbage collection,
string operations, type operations), and builds a working LO runtime on top. The
parts that don't change between projects are pre-implemented so teams can focus on
the interesting work.

## LO-5 reflection (P5)

Our LO-5 feature is runtime reflection, on the native x86-64 back end. A program
can ask an object for its class, list the class's fields and methods, and read
fields, write fields, call methods and create objects by a name computed while it
runs. The runtime checks every reflective access before it touches memory.

| Form | Does |
|---|---|
| `reflect(e)` | Returns a `ReflectInfo` describing `e`'s class |
| `getfield(T, e, name)` | Reads field `name` of `e` as type `T` |
| `setfield(T, e, name, v);` | Writes `v` into field `name` of `e` |
| `invoke(T, e, name, args...)` | Calls method `name` on `e`, returning `T` |
| `new_instance(T, name, args...)` | Creates an object of the class called `name` and runs a constructor |
| `allocate(T, name)` | Creates an object of the class called `name` with default fields, running no constructor |

`ReflectInfo` answers `class_name()`, `parent_name()`, `field_count()`,
`field_name(i)`, `field_type(i)`, `method_count()`, `method_name(i)`,
`method_return(i)`, `method_arity(i)` and `method_param_type(i, j)`.

**Out of scope.** Reflection runs only in native x86-64 code: the interpreter
(`--run`) and the WASM back end (`--compile`) reject a program that uses it with
`E_REFLECT_UNSUPPORTED_TARGET`. Programs cannot add classes, fields or methods
at run time. Methods are found by their unique name, and constructors by arity.

**Documentation.**

- [`planning/lo-5-reflection/lo-5-reflection-fsd.pdf`](planning/lo-5-reflection/lo-5-reflection-fsd.pdf):
  the feature specification. Grammar, type rules, run-time semantics and the
  order of the run-time checks.
- [`design_doc/p5/p5-design.pdf`](design_doc/p5/p5-design.pdf): how it is built.
- [`runtime-abi.md`](runtime-abi.md) §5: every run-time failure, with its exact
  message and exit status. In short, a failed check prints `lo_reflect: <reason>`
  to stderr and exits 140. A null receiver for `invoke`, `getfield` or `setfield`
  exits 102, like an ordinary null method call.

### Building

On x86-64 Linux, with Rust installed, from the repository root:

```sh
cargo build --release --manifest-path compiler/Cargo.toml
cargo build --release --lib --manifest-path rust/Cargo.toml
```

This builds the compiler, `compiler/target/release/lo-compiler`, and the native
runtime, `rust/target/release/liblo_runtime.a`.
[`p5-grading-contract.sh`](p5-grading-contract.sh) has the same commands, plus
the WASM runtime build: `source` it, then run `lo-build`.

### Running an LO-5 program

Compile and link in one step, then run the binary:

```sh
compiler/target/release/lo-compiler --native prog.lo prog \
    --runtime rust/target/release/liblo_runtime.a
./prog < input.txt
echo $?        # main's return value, 102 or 140 on a failed reflective access
```

Or in separate steps, the way the grading contract does:

```sh
compiler/target/release/lo-compiler --emit-asm prog.lo prog.s
as --64 -o prog.o prog.s
cc -no-pie -o prog prog.o rust/target/release/liblo_runtime.a -lpthread -ldl -lm
./prog
```

`lo-compiler --check prog.lo` runs only the front end. It exits 1 and prints an
error code such as `[E_REFLECT_TARGET_TYPE]` if the program is rejected.

### Running our tests

```sh
tests/lo5-reflection/run.sh
```

The suite has 51 programs: 15 that run to completion, 29 that abort at run time,
and 7 that the compiler rejects. Each one checks its exact stdout, stderr and
exit status. [`tests/lo5-reflection/README.md`](tests/lo5-reflection/README.md)
says what each group covers. The demos in [`demos/`](demos/README.md) are
longer example programs, each with its own `run.sh`.

## The three skeletons

Each skeleton is an independently buildable and testable library that produces
both a native static library (for AOT-linked `x86_64-linux` programs) and a WASM
module (imported by student WASM modules). All three implement the exact same
ABI, so an LO program linked against any one of them behaves identically.

- **[`rust/`](rust/)** — Cargo project producing `staticlib`, `cdylib`, and
  `rlib`. `unsafe` is contained at the FFI boundary and in the bump allocator.
  Stubs use `unimplemented!()`. Build and test with `cargo`.
- **[`zig/`](zig/)** — `build.zig` project producing a static library and a WASM
  module. ABI-visible types are `extern struct`; every public entry point is an
  `export fn`. Stubs use `@panic("not implemented")`. Build and test with `zig
  build`.
- **[`cpp/`](cpp/)** — CMake project producing a static library (and a WASM
  target where the toolchain is available). The exported surface is `extern "C"`;
  the implementation uses modern C++20 freely. Stubs use `throw
  std::runtime_error("not implemented")`. Build and test with `cmake` + `ctest`.

The three are kept readable as parallel implementations: same module names
(translated to each language's conventions), same function organization. A reader
who has studied one should find the other two predictable.

## Shared test corpus

The [`tests/`](tests/) directory at the repo root holds **language-agnostic** LO
program fixtures ([`tests/lo_programs/`](tests/lo_programs/)) and their expected
outputs ([`tests/expected/`](tests/expected/)). These are not auto-runnable until
a student's LO compiler exists — they document the conformance shape the eventual
harness will exercise. What verifies each skeleton *today* is its own
language-native unit-test suite (under `rust/tests/`, `zig`'s `zig build test`,
and `cpp/tests/`), which drives the provided entry points directly through the C
ABI.

Our P3 GC stress tests live in [`tests/gc-stress/`](tests/gc-stress/); its
README says what each one checks and how to run them on each target.

## Repository layout

```
lo-runtime/
├── README.md            # this file
├── runtime-abi.md       # the shared ABI specification — read this first
├── LICENSE
├── scripts/
│   └── install-hooks.sh # installs the pre-commit hook (fmt + lint + secrets)
├── tests/
│   ├── lo_programs/     # LO programs that exercise the runtime
│   ├── expected/        # expected outputs (language-agnostic)
│   └── gc-stress/       # our P3 GC stress tests and their runner
├── rust/                # Rust skeleton (Cargo)
├── zig/                 # Zig skeleton (build.zig)
├── cpp/                 # C++ skeleton (CMake)
└── tools/
    └── wasmrun/         # WASM host harness (course toolchain), see below
```

## Picking a skeleton

All three reach the same destination; the choice is about which language your
team wants to write a garbage collector and string routines in.

- **Pick Rust** if you want the strongest compile-time guarantees and don't mind
  reasoning about `unsafe` at the FFI and allocator boundaries. The borrow checker
  helps most once you start writing the collector. Best-documented `wasm32`
  story of the three.
- **Pick Zig** if you want C-like control with no hidden allocations and a small,
  explicit standard library. `extern struct` makes the ABI layout transparent, and
  `comptime` is handy for the descriptor tables. WASM is a first-class target.
- **Pick C++** if your team is already fluent in modern C++ and wants RAII,
  templates, and a mature tooling ecosystem (Catch2, sanitizers, clang-tidy). The
  C ABI is a thin `extern "C"` veneer over an idiomatic C++ implementation.

If your team has no strong preference, Rust is the most-trodden path for this
kind of runtime work and has the gentlest WASM setup.

## The `wasmrun` host harness

[`tools/wasmrun/`](tools/wasmrun/) is a standalone crate providing `wasmrun`,
the WASM host harness for the course toolchain: it supplies the runtime's
`host` I/O imports (not WASI) via the [wasmtime](https://wasmtime.dev/)
embedding API and runs a linked LO module, per the P1 handout. Build and
install it with:

```
cargo install --path tools/wasmrun
```

You shouldn't normally need to do this yourself — the course Dockerfile
installs `wasmrun` automatically as part of the standard build environment.

## Getting started

1. Read [`runtime-abi.md`](runtime-abi.md) — it is the contract every skeleton
   implements and the thing your compiler emits calls against.
2. Install the toolchain for your chosen skeleton (see that skeleton's own
   `README.md`).
3. Run `bash scripts/install-hooks.sh` once to enable the pre-commit hook.
4. Build and test your skeleton; everything provided should pass out of the box.
5. In P3, implement the stubbed entry points (GC, strings, casts). The
   instructor's acceptance baseline is Cheney's semispace with all shared tests
   passing — see [`runtime-abi.md`](runtime-abi.md) §4.5.
