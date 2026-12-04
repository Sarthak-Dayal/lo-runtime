# LO-5 allocation and construction tests

`ValidPrograms/` covers constructor-free defaults, inherited String fields,
collection during allocation, constructor selection and delegation, and
mixed register and stack arguments to a reflective constructor. The stress
cases use a 2 KiB heap to force collection while references and a computed
class name are live.

`RuntimeAbortPrograms/` checks exact status, stdout, and stderr for missing
classes, excluded preamble classes, incompatible requested types, invalid
arity, and static argument mismatches. The validation-order case checks that
the name and both actual arguments are evaluated before the class type check.
`InvalidPrograms/` checks the static target-type and name-expression rules.

Run on x86-64 Linux from the repository root.

```sh
cargo build --release --manifest-path compiler/Cargo.toml
cargo build --release --manifest-path rust/Cargo.toml
tests/lo5-reflection/run.sh
```

Set `LO_COMPILER` and `LO_RUNTIME` to use binaries built elsewhere. The runner
compiles each runtime case with linear scan and spill-all and runs the
marked GC cases at both the default and reduced heap sizes. The reflection
metadata and helper contracts are in [the runtime ABI](../../runtime-abi.md#51-native-rust-reflection-allocation).
