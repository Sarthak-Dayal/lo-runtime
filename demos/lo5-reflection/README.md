# Live Oak reflection demos

Run these on x86-64 Linux with Bash, Cargo, GNU binutils, and GCC. The runner
builds the release compiler and Rust runtime from this checkout, then checks
each demo’s output and exit status. The expected error cases count as passes.

```sh
./demos/lo5-reflection/run.sh
./demos/lo5-reflection/run.sh --list
./demos/lo5-reflection/run.sh construction shared-layout
```

Set `LO_COMPILER` and `LO_RUNTIME` to reuse a compiler and runtime built from
this branch. The runtime environment uses an 8 KiB heap with GC poisoning.

| Case | What to look for |
| --- | --- |
| `construction` | An input flag selects the class name at runtime. `allocate` leaves the inherited integer, string, and Boolean at their defaults. `new_instance` resolves the same class and runs the `this` and `super` constructor chain. |
| `dispatch-and-gc` | A `Metric` variable holds a `BulkMetric`. `invoke` uses the override, and `ReflectInfo` can still report the subclass schema after the receiver and its 200-cell chain are collectible. The replacement chain keeps 200 cells live, so retaining both chains would exceed the 8 KiB heap. |
| `shared-layout` | The runner prints the field-array pointers from emitted assembly. `Parcel`, its subclass `ParcelView`, and unrelated `Manifest` share one pointer. `FlagParcel` uses a separate array because its `units` field is a `bool`. The objects still print their own class names and values. |
| `model-checkpoint` | A perceptron learns an XOR-style rule using a product feature. A reflected checkpoint stores the bias and nested weights by field path. A fresh process rebuilds the model with a different field order and reproduces the scores on eight held-out inputs. |
| `static-field-type` | The compiler rejects a Boolean passed to `setfield(int, …)` with `E_REFLECT_VALUE_TYPE` before it builds an executable. |
| `constructor-static-type` | A `PrivateKey` cast passes constructor validation. An expression declared as `Key` produces the same runtime class and is rejected with `argument type mismatch` and exit 140. The trace shows when the helper runs and when the constructor body runs. |
| `field-runtime-type` | The requested supertype `Resource` permits access to an `InboundFile` field. The stored value still has to satisfy the field’s declared type. The first write succeeds with an `InboundFile`, and the second fails with `value type mismatch` and exit 140. |
| `null-invoke` | The receiver, name, and argument expressions all run in order. Validation encounters the null receiver before looking up the missing method. The program exits 102. |

For a short walkthrough, run `construction`, `shared-layout`, and
`constructor-static-type`. This covers defaults and delegation, evidence from
the generated binary layout, and a side-by-side static type check.

## Model checkpoint walkthrough

```sh
./demos/lo5-reflection/run.sh model-checkpoint
```

Each feature ranges from zero to three. A point is positive when exactly one
feature is below two. This produces two diagonal positive quadrants on the
grid. The learner uses centered features `u = 2*x - 3` and `v = 2*y - 3`
and trains a coefficient for their product `u*v`. That product lets the
decision boundary separate the two quadrants. Training starts from zero
weights and makes twelve passes over the eight points where `x + y` is odd.
Evaluation uses the other eight points.

The save routine follows the model's `weights` reference and enumerates
both objects' fields with `ReflectInfo`. It reads integer leaves with
`getfield` and writes keys such as `weights.weight_xy` into a text checkpoint.
The runner decodes the four named values into the integer stream used by
Live Oak input. A fresh process uses `allocate` to create both objects and
`setfield` to connect them and restore the values. The restored model swaps
the order of `bias` and `weights`. The runner checks exact held-out scores
and predicted labels across the two processes.
