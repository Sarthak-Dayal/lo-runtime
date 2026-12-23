# Contracts and generics for LiveOak

**Design proposal for LO-4 with LO-5 reflection.** A method contract says what the caller must establish, which fields the method can write, and what the caller gets back. The proposed checker proves these promises for every normal return. Termination and freedom from runtime aborts are separate questions.

[First program](#verify-a-withdrawal) · [Annotation reference](#annotation-reference) · [Loops](#advance-a-cursor-without-overflow) · [Generics and overrides](#replace-a-value-through-a-base-reference) · [Reflection](#change-a-field-through-an-alias) · [EBNF](#grammar-delta) · [Checker](#checker-design)

**What works today.** The [current compiler](../compiler/src/main.rs) ignores `//@` lines as comments. You can run `Account.lo` and `Advance.lo` as written and compile `Reflect.lo` for the native target. `Slot.lo` needs the proposed generic syntax. The diagnostics below describe the proposed checker. The [Z3 example](#check-one-obligation-in-z3) works independently today.

## Verify a withdrawal

Save this as `Account.lo`. A withdrawal must update the balance without changing the account number. The caller deliberately makes the withdrawal through a second name for the same object.

```text
class Account(int id, balance;) [
    //@ requires opening >= 0;
    //@ assignable this.id, this.balance;
    //@ ensures this.id = number & this.balance = opening;
    Account(int number, int opening) {
        id = number;
        balance = opening;
    }
] {
    //@ invariant this.balance >= 0;

    //@ requires 0 <= amount & amount <= this.balance;
    //@ assignable this.balance;
    //@ ensures this.balance = \old(this.balance) - amount;
    //@ ensures \result = this.balance;
    int withdraw(int amount) {
        balance = (balance - amount);
        return balance;
    }
}

class Main() {
    int main() {
        Account a, other;
        int left;
        a = new Account(7, 100);
        other = a;
        left = other.withdraw(30);
        //@ assert left = 70;
        //@ assert a.balance = 70 & a.id = 7;
        out.print_int(left);
        out.println();
        return 0;
    }
}
```

From the repository root, run the ordinary LiveOak program with Rust installed.

```sh
cargo build --manifest-path compiler/Cargo.toml
compiler/target/debug/lo-compiler --check Account.lo
compiler/target/debug/lo-compiler --run Account.lo
```

The program prints `70` and exits with status `0`. Today's `--check` checks syntax and types. In the proposed compiler, the shared front end also checks every annotation before execution or code generation. A failed proof stops the build.

| Point in the program | What the checker knows and why |
| --- | --- |
| After `new Account(7, 100)` | `100 >= 0` satisfies the constructor. Its two guarantees establish `a.id = 7` and `a.balance = 100`. |
| At `other.withdraw(30)` | `other = a`, so the balance at entry is `100`. The call satisfies `0 <= 30 & 30 <= 100`. |
| Inside `withdraw` | Name the entry balance `b`. Subtracting a nonnegative amount bounded by `b` gives a value between `0` and `b`. This proves the class invariant even with signed 32-bit arithmetic. |
| Back in `main` | The postconditions give `left = 70 & a.balance = 70`. The write permission covers only the balance, so `a.id` is still `7`. The caller never needs to inspect the method body. |

**Try a bad call.** Change `30` to `120`. The current interpreter prints `-20`. The proposed checker reports the first failure at the call, before either assertion.

```text
Account.lo:28 [E_PRE] other.withdraw(120)
  required  amount <= this.balance
  found     amount = 120, this.balance = 100
  contract  Account.withdraw, Account.lo:12
```

Pass an amount between `0` and `100`. Removing the upper bound from `requires` would move the failure into `withdraw`, where the method must restore the invariant. Try adding `id = id;` before the subtraction. Even a write of the same value requires permission, so the checker rejects it at the assignment.

### Check one obligation in Z3

The weakest liberal precondition of `balance = (balance - amount);` for the goal `balance >= 0` is `balance - amount >= 0`. Substitute the right-hand side for the assigned variable. To find a violation, ask for inputs satisfying the entry facts and the **negation** of that goal.

Save the following as `withdraw.smt2` and run `z3 withdraw.smt2`. The first query includes the withdrawal limit. The second removes just that limit and tries the bad input.

```smt2
(set-logic QF_BV)
(declare-const balance (_ BitVec 32))
(declare-const amount (_ BitVec 32))
(assert (bvsge balance (_ bv0 32)))
(assert (bvsge amount (_ bv0 32)))
(assert (bvslt (bvsub balance amount) (_ bv0 32)))
(push 1)
(assert (bvsle amount balance))
(check-sat)
(pop 1)
(assert (= balance (_ bv100 32)))
(assert (= amount (_ bv120 32)))
(check-sat)
```

Expect `unsat`, then `sat`. The first answer rules out a negative result for **all** legal inputs. The second confirms the concrete overdraft. These queries check one invariant obligation. The compiler would also check the call, the permitted writes and both postconditions.

## Annotation reference

Write each annotation on its own line. The method clauses follow the Java Modeling Language (JML) used by [OpenJML](https://www.openjml.org/tutorial/MethodCalls) and [KeY](https://www.key-project.org/). LiveOak keeps its own expression syntax.

| In Java with JML | In LiveOak |
| --- | --- |
| `//@ requires 0 <= amount && amount <= balance;` | `//@ requires 0 <= amount & amount <= this.balance;` |
| `//@ ensures \result == \old(balance) - amount;` | `//@ ensures \result = \old(this.balance) - amount;` |
| `this.balance = this.balance - amount;` | `balance = (balance - amount);` |

Use `=` for equality, `&` and `|` for Boolean connectives, and `~` for integer negation. Specifications add `!=`, `<=`, `>=` and `=>`. Executable expressions keep LO's parentheses and field syntax.

| Write | Where it goes | What it means |
| --- | --- | --- |
| `//@ invariant this.balance >= 0;` | At the start of the class's method section | Constructors establish it. Each ordinary call must establish it on entry and the method must restore it on return. |
| `//@ requires amount > 0;` | Before a method or constructor | The caller proves this. The body may assume it. |
| `//@ assignable this.balance;` | Before a method or constructor | Limits writes, including writes by callees. `\nothing` protects all existing fields and `\everything` permits all fields. |
| `//@ ensures \result = this.balance;` | Before a method | On normal return, the result equals the final balance. Constructors and `void` methods can promise field facts without `\result`. |
| `//@ ensures this.balance = \old(this.balance) - amount;` | Before a method | `\old` reads the entry state. An unqualified formal in a contract always denotes its entry value. |
| `//@ refine cursor : cursor >= 0;` | Before a local declaration or a method header | Constrains the named local or formal on every write. Use `\result` as the target for a result refinement. |
| `//@ loop_invariant remaining >= 0;` | Immediately before `while` | Prove on entry and after each iteration that reaches the guard again. |
| `//@ assert n = 42;` | At a statement boundary | Prove the fact here, then use it in later steps. |
| `//@ use RoundTrip[int](7, saved, s.value);` | At a statement boundary or in a lemma | Check the lemma's premises and add its instantiated conclusion. |

**Which clauses can I omit?** For a new method, the default requirements and guarantees are both `true`. The receiver invariant, types and any [refinements](#types-and-bindings) still apply. Without `assignable` the method may write any field. An override inherits each omitted part from its parent.

Use a [frame condition](https://www.openjml.org/tutorial/FrameConditions) whenever a caller relies on an untouched field. LiveOak limits explicit lists to fields of `this`. To reuse a fact across methods, write a [Dafny-style lemma](https://dafny.org/dafny/OnlineTutorial/Lemmas.html) and supply its type arguments at the point of use.

## Advance a cursor without overflow

Save this as `Advance.lo`. Here a refinement describes one variable throughout the method. A loop invariant relates several variables at a particular control-flow point.

```text
class Main() {
    //@ requires start >= 0;
    //@ requires 0 <= steps & steps <= 2147483647 - start;
    //@ assignable \nothing;
    //@ ensures \result = start + steps;
    int advance(int start, int steps) {
        //@ refine cursor : cursor >= 0;
        int cursor;
        int remaining;
        cursor = start;
        remaining = steps;
        //@ loop_invariant 0 <= remaining & remaining <= steps;
        //@ loop_invariant cursor = start + (steps - remaining);
        while ((remaining > 0)) {
            //@ assert cursor < 2147483647;
            cursor = (cursor + 1);
            remaining = (remaining - 1);
        }
        return cursor;
    }

    int main() {
        int end;
        end = this.advance(40, 2);
        //@ assert end = 42;
        return 0;
    }
}
```

Run it with the same commands as `Account.lo`. It exits with status `0`. The verifier needs three steps, following the usual [loop proof](https://www.openjml.org/tutorial/Loops).

1. **Entry.** The implicit default `0` satisfies the refinement. At the first guard, `remaining = steps` and `cursor = start`.
2. **Step.** While `remaining > 0`, at least one increment remains. The two invariants and the input bound imply `cursor < 2147483647`. Incrementing one variable and decrementing the other restores both invariants.
3. **Exit.** A false guard and `remaining >= 0` give `remaining = 0`. Substitution yields the promised sum.

Try dropping `steps <= 2147483647 - start` while keeping `steps >= 0`. With `start = 2147483647` and `steps = 1` the assertion fails. An unchecked increment would wrap to `-2147483648`. The equality in `ensures` alone would still hold under wrapping arithmetic.

## Replace a value through a base reference

`Slot.lo` uses the proposed generic types. `replace` returns the displaced value. The client restores it with a second call. This tests whether a caller can trust a generic base contract when dispatch selects a subclass. [VeriFast's Java examples](https://people.cs.kuleuven.be/~bart.jacobs/verifast/examples/) use a mutable cell to explore this same subtyping problem.

```text
//@ lemma RoundTrip[T](T first, T saved, T last)
//@ requires saved = first & last = saved;
//@ ensures last = first;
//@ {}

class Slot[T](T value;) {
    //@ assignable this.value;
    //@ ensures this.value = next;
    //@ ensures \result = \old(this.value);
    T replace(T next) {
        T previous;
        previous = value;
        value = next;
        return previous;
    }
}

class IntSlot extends Slot[int]() [
    //@ ensures this.value = initial;
    IntSlot(int initial) { super(initial); }
] {
    int replace(int next) { return super.replace(next); }
}

class Main() {
    int main() {
        Slot[int] s;
        Slot[bool] flag;
        int saved, removed;
        bool wasSet;
        s = new IntSlot(7);
        saved = s.replace(0);
        removed = s.replace(saved);
        //@ use RoundTrip[int](7, saved, s.value);
        //@ assert s.value = 7 & removed = 0;
        flag = new Slot[bool](true);
        wasSet = flag.replace(false);
        //@ assert wasSet & !flag.value;
        return 0;
    }
}
```

The first call returns `7` and stores `0`. The second returns `0` and stores `7`. `RoundTrip` names the equality argument. Its empty body asks the solver to prove transitivity from the premises. The solver can also prove this small assertion directly. The Boolean call uses the same `Slot` body with a different field type.

### Reject a stronger precondition

Insert this line directly above `IntSlot.replace`, leaving the body unchanged.

```text
//@ requires next > 0;
```

1. Substitute `int` for `T` in `Slot[T]`. Both signatures are `int replace(int)`, so they satisfy LO's [signature rule](../compiler/src/type_checker/inheritance.rs).
2. The caller knows `s` as a `Slot[int]`. Its first call `s.replace(0)` satisfies the base precondition `true`.
3. Dispatch selects `IntSlot.replace`, whose new precondition excludes `0`. The checker must reject the declaration even if this client is absent.

```text
[E_OVERRIDE_PRE] IntSlot.replace cannot implement Slot[int].replace
  required  true => next > 0
  witness   next = 0
  caller    s.replace(0) is legal through Slot[int]
```

**Repair.** Remove the new requirement to inherit the contract. If clients need a positive-only operation, give it a separate name such as `replacePositive` and have it call `this.replace(next)`. The original slot remains callable with zero.

Try two other edits separately on the original override. Adding `//@ ensures true;` replaces both inherited guarantees, so the caller loses the proof that `saved = 7`. Adding `//@ assignable \everything;` would allow writes to unrelated fields. The checker rejects each at the override.

## Change a field through an alias

Save this native LO-5 example as `Reflect.lo`. Run `compiler/target/debug/lo-compiler --check Reflect.lo` and `compiler/target/debug/lo-compiler --dump-ir Reflect.lo` today. Use the [native build instructions](../compiler/README.md#native-project-2) to execute it. The interpreter and WASM target do not support reflection.

```text
class Cell(int value;) {
    //@ assignable \nothing;
    //@ ensures \result = this.value;
    int read() { return value; }

    //@ requires n > 0;
    //@ assignable this.value;
    //@ ensures this.value = n;
    void putPositive(int n) { value = n; }
}

class Main() {
    int main() {
        Cell c, alias;
        int n;
        c = new_instance(Cell, "Cell", 41);
        alias = c;
        setfield(int, alias, "value", 42);
        n = c.read();
        //@ assert n = 42;
        return invoke(int, c, "read");
    }
}
```

The ordinary call `c.read()` observes the write through `alias`. The final reflective call returns `42` at runtime. The verifier can prove the assertion about `n` from the ordinary call's contract. It gives the result of `invoke` only its validated type.

**Try a restricted method.** Insert `invoke(void, c, "putPositive", 1);` just before the return. In the proposal this passes type checking and aborts with status `140` before entry. A name-based call can reach `putPositive` with any `int`, including zero. The same call written `c.putPositive(1);` has a proof at the call site and succeeds. It changes the final result to `1`.

**Try a broken invariant.** In `Account.lo`, insert `setfield(int, other, "balance", (~1));` before the withdrawal. The write passes the LO-5 type test. The next call cannot prove the receiver invariant. A verifier that retained the old balance under the name `a` would be unsound.

## Grammar delta

Use the [LO-4 production index](wasm-production-index.md), the [parser](../compiler/src/parser.rs) and the [LO-5 reflection grammar](lo5-reflection-fsd/sections/03-grammar.tex) for unchanged syntax. Quotes denote literal tokens. Brackets outside quotes mean optional, braces mean repetition, and commas concatenate. `Identifier`, `Num`, `StringLiteral`, `MethodName`, `Actuals` and the unchanged alternatives of `Expr` and `Stmt` retain their LO meanings.

### Scanning and attachment

Recognize `//@` at the first non-whitespace position of a line before the [lexer](../compiler/src/lexer.rs) discards comments. Tokenize only that line as specification text. A marker introduces one complete clause, lemma header, proof step or brace line. Every continuation of a lemma has its own marker. Blank lines and ordinary comments are trivia. A misplaced, unfinished or unknown annotation is an error. A string containing `//@` is still a string.

Recognize `\old`, `\result`, `\nothing`, `\everything`, `!=`, `<=`, `>=` and `=>` in specification text. Match the longest token first. Clause words are contextual, so an existing method named `requires` remains legal. The parser uses the word after `//@` to choose a production. Annotations attach to the next construct in the same scope.

### Declarations and types

```ebnf
Program         = { ClassDecl | LemmaDecl } ;                         (* P1 *)
ClassDecl       = "class", Identifier, [ TypeParams ],
                  [ "extends", NamedType ], "(", { VarDecl }, ")",
                  [ "[", Constructor, { Constructor }, "]" ],
                  "{", { ClassInv }, { Method }, "}" ;                (* P4 *)
Constructor     = { Clause }, Identifier, "(", [ Formals ], ")", "{",
                  [ ( "this" | "super" ), "(", [ Actuals ], ")", ";" ],
                  { LocalDecl }, { Stmt }, "}" ;                      (* P5,P6 *)
Method          = { Clause | Refinement }, TypeHead, MethodName,
                  "(", [ Formals ], ")", Block ;                      (* P7 *)
Formals         = Binder, { ",", Binder } ;                            (* P9 *)
Binder          = PlainType, Identifier ;
VarDecl         = PlainType, Identifier, { ",", Identifier }, ";" ;    (* P11 *)
LocalDecl       = { Refinement }, VarDecl ;
Block           = "{", { LocalDecl }, Stmt, { Stmt }, "}" ;           (* P12 *)

TypeParams      = "[", Identifier, { ",", Identifier }, "]" ;
TypeArgs        = "[", PlainType, { ",", PlainType }, "]" ;
NamedType       = Identifier, [ TypeArgs ] ;                           (* P36 *)
PlainType       = "int" | "bool" | "String" | NamedType ;
TypeHead        = "void" | PlainType ;
```

The brackets after a class name bind type parameters. The brackets after its field list still enclose constructors. A constructor uses the bare declaring name. For local declarations, extend `is_start_of_var_decl` to recognize `Identifier "["` in addition to `Identifier Identifier`. While parsing `((Box[int]) x)`, consume the bracketed type before reading the operand. Retain the existing disambiguation for `((x))` and `((x) + y)`.

### Contracts and proof steps

```ebnf
ClassInv        = "//@", "invariant", Formula, ";" ;
Clause          = Require | Ensure | Frame ;
Require         = "//@", "requires", Formula, ";" ;
Ensure          = "//@", "ensures", Formula, ";" ;
Frame           = "//@", "assignable",
                  ( "\nothing" | "\everything" | Field, { ",", Field } ), ";" ;
Field           = "this", ".", Identifier ;
Refinement      = "//@", "refine", ( Identifier | "\result" ), ":", Formula, ";" ;

Stmt            = OtherStmt | WhileStmt | ProofStep ;
WhileStmt       = { LoopInv }, "while", "(", Expr, ")", Block ;        (* P15 *)
LoopInv         = "//@", "loop_invariant", Formula, ";" ;
ProofStep       = "//@", "assert", Formula, ";"
                | "//@", "use", Identifier, [ TypeArgs ], "(",
                  [ SpecExpr, { ",", SpecExpr } ], ")", ";" ;
LemmaDecl       = "//@", "lemma", Identifier, [ TypeParams ],
                  "(", [ Formals ], ")", { Require }, Ensure, { Ensure },
                  ProofBody ;
ProofBody       = "//@", "{", "}"
                | "//@", "{", ProofStep, { ProofStep }, "//@", "}" ;
```

`OtherStmt` comprises P13, P14, P16–P19, P58 and P59 with the updated `Block`. After proof erasure, each method or nested block must still have an executable statement. Keep the existing constructor body and delegation checks. A proof step cannot precede `this(...)` or `super(...)`. A lemma body contains only proof steps.

### Expressions

```ebnf
Formula         = SpecExpr ;
SpecExpr        = Disjunction, [ "=>", SpecExpr ] ;
Disjunction     = Conjunction, { "|", Conjunction } ;
Conjunction     = Relation, { "&", Relation } ;
Relation        = Sum, [ ( "=" | "!=" | "<" | "<=" | ">" | ">=" ), Sum
                       | "instanceof", NamedType ] ;
Sum             = Product, { ( "+" | "-" ), Product } ;
Product         = Prefix, { "*", Prefix } ;
Prefix          = ( "!" | "~" ), Prefix | Atom ;
Atom            = ( Identifier | "this" ), [ ".", Identifier ]
                | Num | StringLiteral | "true" | "false" | "null"
                | "\result" | "\old", "(", SpecExpr, ")" | "(", SpecExpr, ")" ;
```

Implication associates to the right. Arithmetic associates to the left. Arithmetic and ordering require `int` operands. Logical operators and the top level of a formula require `bool`. Equality accepts matching value types and compatible class references, including `null`. Write `0 <= x & x <= n` for a range. Specifications have no calls, allocation, assignment or reflection. In executable code, write `balance` for a field of the current object. In a specification, write `this.balance`.

The following alternatives spell out every executable type operand affected by specialization. Replace the corresponding alternatives inside `Expr` and `OtherStmt`. P54 keeps its existing shape.

```ebnf
NewExpr         = "new", NamedType, "(", [ Actuals ], ")" ;            (* P22 *)
CastExpr        = "(", "(", TypeHead, ")", Expr, ")" ;                (* P29 *)
TypeTest        = "(", Expr, "instanceof", NamedType, ")" ;           (* P30 *)
ReflectExpr     = "reflect", "(", Expr, ")" ;                         (* P54 *)
GetField        = "getfield", "(", TypeHead, ",", Expr, ",", Expr, ")" ; (* P55 *)
Invoke          = "invoke", "(", TypeHead, ",", Expr, ",", Expr,
                  [ ",", Actuals ], ")" ;                             (* P56 *)
NewInstance     = "new_instance", "(", TypeHead, ",", Expr,
                  [ ",", Actuals ], ")" ;                             (* P57 *)
SetField        = "setfield", "(", TypeHead, ",", Expr, ",", Expr,
                  ",", Expr, ")", ";" ;                               (* P58 *)
InvokeStmt      = Invoke, ";" ;                                        (* P59 *)
Allocate        = "allocate", "(", TypeHead, ",", Expr, ")" ;          (* P60 *)
```

Apply the existing type checks after resolution. P22, P29, P30, P57 and P60 require class targets. The field forms reject `void`. Expression `invoke` requires a value type and statement `invoke` requires `void`. LO-5 restrictions on preamble classes still apply.

## Checker design

### Types and bindings

Resolve class and lemma headers before bodies. Reject duplicate parameters, missing or extra arguments, inheritance cycles and generic `Main`. Resolve type variables by owner and index before class lookup. Specialize the parent in `extends` before looking up members or a delegated constructor. Keep [LiveOak's entry checks](../compiler/src/type_checker/entry_point.rs), including a zero-argument constructor. The generated entry point must prove the preconditions of that constructor and `Main.main()`.

- **Generic classes are invariant.** `Slot[Dog]` cannot stand in for `Slot[Animal]`. A client could otherwise replace a dog with a cat. `IntSlot` is a subtype of `Slot[int]` through its explicit parent. Compare arguments structurally. Constructors belong to their own class and are selected by arity.
- **Check a template once.** A parameter `T` admits copying and equality at that same type. Arithmetic, member lookup, `new T()` and a bare `null` assigned to `T` lack justification for all specializations. Ordinary class references remain nullable. Distinct parameters may later have the same type. Never infer disjointness from their names.
- **Resolve proof names separately.** Contracts see `this`, its fields and entry formals. Only non-`void` method postconditions and result refinements can mention `\result`. Allow `\old(e)` only in method postconditions, with neither nesting nor `\result` inside. Class invariants see only the receiver and its fields.
- **Limit field reads.** Contracts and class invariants can read only `this.f`. Body assertions, lemma arguments and loop invariants can also use current locals and formals, including `x.f`. Require a statically declared field and prove `x != null` before reading it. Allow one field selection, with no chaining.
- **Refine a value.** The predicate can mention only its target and literals. Resolve a local target in the following declaration and a formal or result in the following method. Reject duplicate or unmatched targets. Check the underlying LO type first. Prove the predicate for every write, including the implicit default of a hoisted local at frame entry. Use `0`, `false`, `""` or `null` as appropriate and an arbitrary well-typed value for abstract `T`. Fields and constructor parameters have plain types.
- **Check lemmas independently.** A lemma sees only its type and value parameters, with no heap reads. Reject cyclic `use` dependencies. In dependency order, introduce arbitrary well-typed parameters, assume the requirements, prove each step and then prove every conclusion. At `use`, substitute actuals by binding ID without capture, prove all premises, then add the conclusions. There is no unchecked axiom or `assume` statement.

### Constructors, invariants and overrides

Collect the clauses into three parts. Conjoin `requires` and formal refinements into `Pre`. Conjoin `ensures` and the result refinement into `Post`. Allow at most one `assignable` clause to define the write set `W`. New declarations default to `true`, `true` and `\everything` respectively.

A [class invariant](https://www.openjml.org/tutorial/Invariants) acts as both a receiver precondition and a postcondition on every method. In this first version only a root class can declare one. All descendants inherit it unchanged. This keeps a subclass from silently adding an entry condition. Constructors must establish it on exit. They get no invariant assumption on entry. A method can temporarily break the invariant internally, but must prove it again before calling another method on the same object.

Start `new` with a fresh object and LO field defaults. Check each explicit constructor under its requirements. Treat `this(...)` and `super(...)` as checked calls on the same receiver, including any effects of argument evaluation. A delegated constructor can see a receiver already modified by those effects, so verify its body from arbitrary well-typed fields satisfying its requirements. The implicit root constructor writes its fields in declaration order and guarantees each field equals its argument. Check its invariant for all such arguments. Use an explicit constructor with a requirement when that proof fails.

For overrides, align formal bindings by position, substitute parent type arguments and retain the inherited virtual slot. The underlying parameter and result types must match exactly. Each omitted part (`Pre`, `Post` or `W`) inherits its parent definition. A supplied part replaces that part and must pass the following checks, with the receiver invariant included on both sides.

```text
PreBase                                       => PreChild
PreBase & PostChild & UnchangedOutside(WChild) => PostBase
WChild                                         ⊆ WBase
```

Compare the same receiver, arguments, entry heap, exit heap and result. `UnchangedOutside(WChild)` equates every pre-existing field outside the child's frame across those heaps. Check the body against the resulting child contract as well. [JML specification inheritance](https://www.openjml.org/tutorial/InheritingSpecifications) supports multiple behavior cases. LiveOak uses one effective contract per slot and these explicit refinement checks.

### Calls, fields and control flow

Keep one versioned heap shared by all variable names. For each resolved field `f`, model its values as a map `H_f` indexed by object identity. A write `r.f := v` in the proof model produces `store(H_f, r, v)`. A later read through `a` returns `v` if `a = r` and the previous value otherwise. Preserve this conditional when aliasing is uncertain. Capture immutable entry maps for `\old`.

Key a field by its declaration, including the owner's type arguments. An inherited field and the parent's field share a map. If two generic views might coincide after substitution but their symbolic sorts differ, invalidate affected facts in both views on a write. Otherwise `Slot[T]` and `Slot[U]` could incorrectly look independent when both specialize to `Slot[int]`.

1. **Enter a body.** Save entry formals, initialize locals and assume the effective precondition. Track the path condition, current variable bindings, heap and enclosing frame. Check all bodies, including ones without contracts that call specified methods.
2. **Evaluate in [LO order](../compiler/src/interpreter/eval.rs).** Evaluate each receiver and argument once, left to right. Split branches, including short-circuit expressions. For a virtual call, handle the null abort after argument evaluation. On the dispatch path, snapshot the heap at that point and prove the static receiver's effective precondition. A `super` call uses the resolved ancestor's contract.
3. **Check effects.** For each write and each call, check that every location it may write on a pre-existing object is in the enclosing frame. Substitute the actual receiver into the callee's frame. Writes to an object allocated since the enclosing method began are allowed by that method's frame. The constructor must still obey its own frame. Local writes, allocation itself and I/O do not change pre-existing user fields.
4. **Resume a call.** On a normal return, replace the permitted locations with fresh typed values and preserve all other locations. For `\everything`, forget mutable field facts across all aliases. Introduce a fresh result if needed and assume the instantiated postcondition relating the two heaps. This rule also handles recursion under partial correctness.
5. **Check a loop.** Prove each invariant on entry. Give the locals, formals and heap locations the guard or body may write fresh values, retaining only justified refinements and unaffected facts. Assume the invariants, evaluate the guard, and prove the invariants on every back edge. The false guard exits with its effects. A `break` exits with its own facts, without assuming a false guard. Omitted invariants mean `true`.
6. **Exit.** At every return, evaluate the result and prove the postcondition against the method entry snapshot. Check constructor and `void` fallthrough too. Retain proved assertions only for the variable and heap versions they describe.

### Reflection and specialization

Collect concrete runtime types from nongeneric classes and runtime type occurrences, including reflection operands. Follow substituted parents and member dependencies. Reserve each `(class, arguments)` key before descending. Reuse `Node[int]` for a self-reference. Conservatively reject a revisit to the same template with greater argument nesting depth on a dependency path, reporting the chain, for example `Grow[int] → Grow[Slot[int]]`.

Each closed class receives a parent-first layout, pointer map, vtable and descriptor. Give it a canonical name such as `Slot[int]` or `Pair[int,bool]` without spaces. Use an escaped, collision-free symbol for the assembler. `ReflectInfo` reports the canonical name and instantiated parent. A string alone cannot cause specialization. A lookup for an uncollected class follows the existing unknown-class path.

| LO-5 operation after evaluating its operands | Proof rule on success |
| --- | --- |
| `reflect` and metadata queries | Preserve user fields. Class identity is stable. |
| `getfield` | For a literal name resolving to a known typed field, read its heap map. Otherwise use a fresh value of the checked type. |
| `setfield` | For a known field, check write permission and update the same map as an ordinary write. For an unknown target require an unrestricted frame and forget mutable field facts. |
| `allocate` | Return a fresh object with default fields. No constructor ran, so no constructor guarantee or class invariant follows automatically. |
| `new_instance` | Validate the selected constructor and its eligibility. Conservatively allow arbitrary writes and return a fresh typed reference on success. |
| `invoke` | Validate the actual implementation and its eligibility. Conservatively allow arbitrary writes. Assume only the checked result type on return. |

The last two forms require an unrestricted caller frame. To mark a specialized method eligible, prove its full precondition, including any receiver invariant, for **all** well-typed arguments and all type-correct states of a non-null receiver. The proof cannot assume the invariant, since `allocate` and `setfield` may bypass it. For reflective construction prove the constructor's requirements for every well-typed argument tuple on a freshly defaulted receiver. A failed or unresolved eligibility query leaves the bit clear. Direct calls remain available with their ordinary proof obligations.

Add the bit to `MethodMeta` and use the reserved flags word in `CtorMeta`. Keep the [metadata emitter](../compiler/src/ir/reflect_metadata.rs) and [runtime layouts and checks](../rust/src/reflect.rs) in sync. Check the bit after existing name, type and arity validation and before returning the code cell. A clear bit aborts with `140` and a diagnostic recommending a direct call. Preserve existing null dispatch and validation error precedence. These are proposed native changes. [LO-5 fixtures](../tests/lo5-reflection/README.md) remain the compatibility tests.

### Compiler integration and diagnostics

| Stage | What to retain |
| --- | --- |
| [Lexer](../compiler/src/lexer.rs) and [parser](../compiler/src/parser.rs) | Source spans for each clause, a separate specification expression tree, refinements, lemma bodies and type argument lists. |
| [Type checker](../compiler/src/type_checker.rs) and [class table](../compiler/src/type_checker/class_table.rs) | Interned type applications, parameter IDs, parent substitutions, resolved field IDs, slots, contracts and lemma dependencies. |
| Verification | For each obligation save the source span, kind, hypotheses, goal and mapping from solver symbols back to source names. |
| [Typed program](../compiler/src/type_checker/typed_ast.rs) and native metadata | After successful proofs, specialize, compute eligibility and erase proof syntax. Pass concrete types and ordinary statements to existing back ends. |

Use Boolean values, [32-bit bit vectors](https://smt-lib.org/theories-FixedSizeBitVectors.shtml), reference identities, typed field maps and abstract sorts. Equality compares strings by content and objects by identity. `instanceof` is false on `null`. Use only membership facts justified by typing, ancestry or executed tests. Model signed comparisons and wrapping operations as in the [interpreter](../compiler/src/interpreter/eval.rs), including `x / 0 = ~1` and `x % 0 = x` in executable code. For unsupported computations, conservatively forget their result while preserving all possible effects.

Ask the solver whether `hypotheses & !goal` is satisfiable. `unsat` proves the obligation. For `sat`, report the failing clause and a witness, marking models from over-approximation as candidates. Report `unknown` and timeouts as unresolved. Failed or unresolved mandatory proofs block code generation. The verifier and SMT solver are trusted.

### Acceptance checks

| Change | Expected result |
| --- | --- |
| Run an existing LO-4 or LO-5 program without annotations | Preserve existing syntax, dispatch, output and abort order. |
| Change `a.id = 7` to `a.id = 8` in the account assertion | Reject the assertion. Omitting the withdrawal frame also loses the proof of `a.id = 7`. |
| Refine an `int` local to be strictly positive | Reject its default initialization to `0`, even if the next statement writes `1`. |
| Remove the second loop invariant in `advance` | The checker loses the relation between the cursor and remaining work. Report the first unproved goal. |
| Use bare `Slot`, assign `Slot[Dog]` to `Slot[Animal]`, or call a lemma with the wrong arity | Reject during type checking. |
| Make two lemmas use each other or assert `n + 1 > n` for arbitrary `int n` | Report the cycle or the counterexample `n = 2147483647`. |
| Strengthen `IntSlot.replace`, weaken its guarantee or widen its frame | Reject the corresponding override obligation at its declaration. |
| Use `allocate` on a class whose invariant excludes defaults | Require a proof of the invariant before the first ordinary method call. |
| Invoke a restricted method with a mismatched return tag | Report the existing tag error first. A matching tag reaches the eligibility check. |
