# LO-5 native reflection tests

`ValidPrograms/` covers constructor-free defaults, inherited String fields,
collection during allocation, constructor selection and delegation, and
mixed register and stack arguments to a reflective constructor. The stress
cases use a 2 KiB heap to force collection while references and a computed
class name are live. The `invoke_*` cases cover dynamic dispatch through a
parent-typed receiver, inherited methods, int/bool/String/class returns, the
void statement form, null and subclass arguments, and eight arguments with
collection inside the callee.
The `field_*` cases cover getfield and setfield on int, bool, String and class
fields: computed names, neighbouring slots left intact, inherited fields
through a parent-typed receiver, a Node field read and written through the
supertype Serial, and a field-held object kept alive across collections.

`RuntimeAbortPrograms/` checks exact status, stdout, and stderr for missing
classes, excluded preamble classes, incompatible requested types, invalid
arity, and static argument mismatches. The validation-order case checks that
the name and both actual arguments are evaluated before the class type check.
The `invoke_*` aborts cover a null receiver (after every operand's side
effects, exit 102), an unknown method, a requested-type mismatch, wrong arity, and an
argument whose static type is not a subtype of the parameter.
The `field_*` aborts (exit 140) cover a null receiver after the name and value
are evaluated, an unknown field, primitive and class requested-type
mismatches, a value whose class does not fit the field, and the check order
(null receiver, then unknown field, then requested type, then value).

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

The `reflect_*` cases cover all ten ReflectInfo queries without `invoke`,
inherited fields, overriding-method enumeration, empty classes, root parent
names, type-only use, negative/upper-bound query indices, `reflect(null)` (140),
and query calls on null (102). `reflect_gc` checks fresh ReflectInfo identity,
passing/returning and field storage, and uses two graphs that cannot coexist in
2 KiB to check that ReflectInfo does not retain its source receiver. The same
case exercises allocating String queries after repeated collections.
