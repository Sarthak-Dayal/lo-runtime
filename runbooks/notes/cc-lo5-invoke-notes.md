# LO-5 P5.5 — `invoke` and method metadata (branch `lo5/rahik-invoke`)

Based on `lo5/sarthak-allocation` (allocate / new_instance).

## What got done

`invoke` in both forms (P56 expression, P59 `void` statement), type rules
T-Invoke / T-InvokeStmt with the new `E_REFLECT_RECEIVER_TYPE`, per-class method
records filling the slots Sarthak reserved in `ClassMeta`, and the Rust helper
`lo_reflect_method`. Lowering evaluates receiver, name and actuals left to right,
validates, then makes an indirect call through the method record's code cell.
12 new test programs in `tests/lo5-reflection/`; the full suite (45 cases) passes in the
lo-x86 VM under both allocators and the 2 KiB heap.

## Deferred

- No ReflectInfo queries (`method_name`, `method_arity`, ...) yet: those are
  P5.2. The records already hold what they need (name, arity, return tag,
  parameter tags, in vtable order).
- WASM and the interpreter reject `invoke`, the same as Sarthak's forms.

## Watch for

- Method records are emitted only when `ReflectionUses.invoke` is set
  (`reflect_metadata::define`). When `reflect` lands, the ReflectInfo method
  queries need them too: emit them for `uses.invoke || uses.reflect`.
- `reflect_metadata::argument_tags` is shared. For `invoke`, the array starts
  with the requested return tag, then one tag per actual.
- `lo_reflect_method` finds the receiver's metadata by scanning the class table
  for its descriptor (linear). It's fine at course scale; a descriptor-to-metadata
  pointer would avoid the scan but would change the descriptor layout.
- The two `cargo clippy -D warnings` failures in the compiler
  (`type_checker/errors.rs` enum prefix, `bodies/expressions.rs` identical
  blocks) are already on `main`. They're from a newer clippy, not this branch.

## Ambiguities for DC / SC

1. **Exact return match.** Following §5a, the method's return type must equal
   T exactly. `invoke(Shape, o, "m")` on a method returning `Circle` aborts
   with `type mismatch` even though `Circle <= Shape`. Confirm this is intended.
2. **Null literal receiver.** `invoke(int, null, "m")` type-checks and aborts
   at run time with exit 102 (`lo_reflect: null receiver`), after every
   operand is evaluated. This follows the revision decision: a null `invoke`,
   `getfield` or `setfield` receiver behaves like ordinary null dispatch, while
   `reflect(null)` and the other reflective failures keep 140. The FSD (§5a, §6, test 9) still says
   140 and needs the same revision. E_REFLECT_RECEIVER_TYPE fires only for
   primitive and non-user class types.
3. **Front-end overlap.** The `invoke` keyword and productions were added here,
   not in P5.1. Neha's front end should add `reflect` / `getfield` /
   `setfield` beside them.
4. **ABI §5.1** now also documents method records and `lo_reflect_method`.
   This needs DC sign-off along with Sarthak's section.
