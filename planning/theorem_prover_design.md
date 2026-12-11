# LiveOak theorem prover and generics

## Design decisions

LiveOak will verify method contracts, assertions, refinements, and lemmas at compile time. A lemma is a proof-only declaration whose body establishes its `ensures` clauses under its `requires` clauses. Each `use` checks the lemma's precondition and then makes the instantiated conclusion available. This is the Dafny model of ghost lemmas. A small language for proof steps gives users a way to explain an intermediate fact while keeping proof search in the verifier. [Dafny, *Lemmas and Induction*](https://dafny.org/dafny/OnlineTutorial/Lemmas.html)

| Decision | Reason |
| --- | --- |
| First-order formulas over values | Method inputs, results, and local assignments support useful contracts. Restricting observations to values, reference identity, and class membership avoids needing a model of heap aliasing and reflective mutation. |
| Universal type and value parameters on lemmas | One body can prove equality properties for `int`, `bool`, and class values. At a `use` site, substitution gives the solver a quantifier-free formula. Lemma bodies consist of assertions and calls in an acyclic dependency graph. |
| Explicit, invariant type parameters on classes | Members can use their enclosing class's parameters. A mutable `Box[Dog]` must keep its field type even if `Dog` extends `Animal`. Fixed class parameters also give each specialized class one concrete signature per virtual slot. |
| Monomorphized runtime classes | Specialization gives each concrete class its own field layout, pointer map, parent descriptor, and method signatures. Those are already the units used by native reflection and GC. The cost is more code and metadata for additional instantiations. |
| SMT discharges verification conditions | The compiler extracts logical obligations from the typed program. A solver handles Boolean reasoning, equality, and machine arithmetic. The verifier and solver are both trusted for this version. |

Method postconditions apply to normal returns. Termination and freedom from existing runtime aborts are outside that guarantee. Class fields and constructor parameters have plain underlying types. Refinements apply to method parameters, results, and locals, where the checker can verify every source of a value. Reflection can still inspect and mutate ordinary fields through its existing checked interfaces.

## Grammar delta

This delta uses the production numbers in the [LiveOak grammar](https://www.cs.utexas.edu/~sidchat/cs378h/LO0-LO4-grammar.pdf#page=7) and the [LO-5 reflection grammar](lo5-reflection-fsd/sections/03-grammar.tex). Quoted items are tokens. Brackets outside quotes mark optional productions, and braces outside quotes mark repetition. `Identifier`, `Num`, `StringLiteral`, and `Actuals` use the host identifier, integer literal, string literal, and actual argument grammars.

### Declarations and types

```ebnf
Program          = { ClassDecl | LemmaDecl } ;                  (* P1 *)
ClassDecl        = "class", Identifier, [ TypeParams ],
                   [ "extends", NamedType ], "(", { FieldDecl }, ")",
                   [ "[", ConstructorDecl, { ConstructorDecl }, "]" ],
                   "{", { MethodDecl }, "}" ;                   (* P4 *)
ConstructorDecl  = Identifier, "(", [ PlainFormals ], ")", "{",
                   [ ( "this" | "super" ), "(", [ Actuals ], ")", ";" ],
                   { LocalDecl }, { Stmt }, "}" ;               (* P5 / P6 *)
MethodDecl       = ReturnType, MethodName, "(", [ MethodFormals ], ")",
                   [ Contract ], Block ;                       (* P7 *)
PlainFormals     = Binder, { ",", Binder } ;
MethodFormals    = ValueType, Identifier, { ",", ValueType, Identifier } ;
FieldDecl        = PlainType, Identifier, { ",", Identifier }, ";" ;
LocalDecl        = ValueType, Identifier, { ",", Identifier }, ";" ;
Block            = "{", { LocalDecl }, Stmt, { Stmt }, "}" ;    (* P12 *)

TypeParams       = "[", Identifier, { ",", Identifier }, "]" ;
TypeArgs         = "[", PlainType, { ",", PlainType }, "]" ;
NamedType        = Identifier, [ TypeArgs ] ;                   (* P36 *)
PlainType        = "int" | "bool" | "String" | NamedType ;
TypeHead         = "void" | PlainType ;
ReturnType       = "void" | ValueType ;
ValueType        = PlainType | Refinement ;
Refinement       = "@proof", "refine", "(", Binder, ":", Formula, ")" ;
Binder           = PlainType, Identifier ;
```

Update `new` (P22) and the target of `instanceof` (P30) to use `NamedType`. Parse the cast target (P29) and the type operands of `getfield`, `setfield`, `invoke`, `new_instance`, and `allocate` (P55–P60) with `TypeHead`. Apply the existing operation-specific checks to the resolved type. For example, a cast target must resolve to a class application, and statement-form `invoke` takes `void`. The constructor name is the declaring class's bare identifier. Its class parameters are already in scope. A subclass supplies all parent type arguments, and the existing delegation check uses the instantiated parent constructor signature.

### Contracts, lemmas, and formulas

```ebnf
Contract         = "@proof", "contract", "{", { Require }, { Ensure }, "}" ;
Require          = "requires", Formula, ";" ;
Ensure           = "ensures", Formula, ";" ;

LemmaDecl        = "@proof", "lemma", Identifier, [ TypeParams ],
                   "(", [ PlainFormals ], ")", { Require }, Ensure, { Ensure },
                   "{", { ProofStep }, "}" ;
ProofStep        = "assert", Formula, ";"
                 | "use", Identifier, [ TypeArgs ],
                   "(", [ SpecExpr, { ",", SpecExpr } ], ")", ";" ;
Stmt             = HostStmt | "@proof", ProofStep ;
WhileStmt        = "while", "(", Expr, ")",
                   [ "@proof", "invariant", "(", Formula, ")" ], Block ; (* P15 *)

Formula          = SpecExpr ;
SpecExpr         = Disjunction, [ "=>", SpecExpr ] ;
Disjunction      = Conjunction, { "|", Conjunction } ;
Conjunction      = Relation, { "&", Relation } ;
Relation         = Sum, [ ( "=" | "!=" | "<" | "<=" | ">" | ">=" ), Sum
                        | "instanceof", NamedType ] ;
Sum              = Product, { ( "+" | "-" ), Product } ;
Product          = Prefix, { "*", Prefix } ;
Prefix           = ( "!" | "~" ), Prefix | Atom ;
Atom             = Identifier | Num | StringLiteral | "true" | "false" | "null"
                 | "this" | "\result" | "(", SpecExpr, ")" ;
```

`HostStmt` is the existing statement grammar with the updated `WhileStmt`. Recognize `@proof` as a single token. Its following word distinguishes a local `refine` declaration from an `assert` or `use` statement. The words after `@proof` and inside proof syntax are contextual keywords. Recognize `=>`, `!=`, `<=`, and `>=` as single tokens. The square bracket following a class name in the header starts type parameters. The square bracket following the field list starts constructors. Inside a type, an optional bracketed argument list follows the name. These positions are distinct from the project's reflection keywords in the current lexer. [Lexer](../compiler/src/lexer.rs) · [Parser](../compiler/src/parser.rs)

## Static semantics

**Types.** Resolve a bare type name against the enclosing type-parameter scope and then the class table. Check parameter names for duplicates and verify the arity of each class or lemma application. A type variable can appear as a value type or type argument. Class-only positions require a named class with its full argument list. Treat `C[A]` and `C[B]` as the same type only when their arguments match structurally. Follow instantiated parent links to compute subtyping. A class application admits `null` under the existing class-reference rules.

**Formula scopes.** A formula has Boolean sort. A refinement predicate sees its own bound value. A method contract sees `this` and entry values of the formals, and `\result` is bound only in a non-`void` method's `ensures`. A lemma sees its declared parameters. Assertions and loop invariants in executable bodies see `this` and the current values of in-scope locals and formals. Equality is available on each logical sort, including an abstract type parameter. Reference equality uses identity, and a class type test is false on `null`. Arithmetic requires `int`. Quantification is implicit in the declaration of lemma parameters, and proof blocks contain only assertions and lemma uses.

**Refinement and contract obligations.** To use a value at type `@proof refine(T v : P)`, check its underlying type and prove `P` with the value substituted for `v`. This applies to every local initialization or write. Check implicit defaults at frame entry under LO's flat local scope. A default for abstract `T` supplies a fresh value of that type during verification. For a formal with a refinement, fold it into the effective `requires`. If a formal can be reassigned, the refinement also applies to each assignment. Fold a refined return type into the effective `ensures` using `\result`. The verifier can use a value's proven predicate while tracking the same value version.

Conjoin each list of clauses, with an empty list denoting `true`. An overriding header with neither a contract block nor a refinement inherits its parent's effective contract. An overriding header with its own annotation supplies a contract that must satisfy the override obligations. Ordinary calls use the effective contract of the static receiver type. A `super` call uses the resolved ancestor implementation's contract. The synthesized call to `Main.main` must also discharge its precondition.

**Overrides.** Walk classes in parent-first order. Substitute the type arguments from the child's `extends` clause through the parent's inherited signature and contract. Align receiver, formal, and result bindings before comparing. Require identical underlying parameter and result types, and discharge these two obligations for well-typed receivers and arguments.

```text
PreBase                     => PreChild
PreBase & PostChild         => PostBase
```

The first implication admits every call allowed by the parent. The second recovers the parent's guarantee for each such call that returns normally. Check each implementation against its own effective contract. These rules let a caller reason from the static receiver type even when the virtual slot selects a different implementation. [LiveOak reference, sections 4.3–4.4](https://www.cs.utexas.edu/~sidchat/cs378h/LO-language-reference.pdf#page=32) · [Leavens and Naumann, *Behavioral Subtyping*](https://www.cs.ucf.edu/~leavens/tech-reports/ISU/TR06-20/TR.pdf)

## Data structures and compiler stages

The current front end gathers declarations, resolves inheritance, checks the entry point, and checks bodies. Extend those stages with generic type resolution and retain source locations through proof checking. Lower verified, specialized programs to the existing typed-program interface. [Type checker](../compiler/src/type_checker.rs) · [Class table](../compiler/src/type_checker/class_table.rs) · [Typed AST](../compiler/src/type_checker/typed_ast.rs)

| Structure | Fields and use |
| --- | --- |
| Surface AST | Add lemma declarations to `Program`, type parameters and a parent type application to `ClassDecl`, optional contracts to methods, optional invariants to loops, and assertion and lemma-use statements. Keep proof expressions distinct from executable `Expr`. |
| Resolved types | Intern primitives, `Param(owner, index)`, and `Class(class_id, args)`. Keep a refinement as its base type ID, binder ID, and typed predicate. An interning key makes structural type equality and specialization lookup straightforward. |
| Class templates and method entries | Key templates by declaration ID. Record type parameters, parent application, fields, constructors, and the effective method entries. An entry carries the instantiated signature, slot, implementation owner, and effective contract. Populate the existing `ClassTable` for closed instances after specialization. |
| Lemma table | Store type and value binders, the precondition and conclusion, a typed proof body, dependency IDs, and verification state. Only a verified dependency can supply a conclusion. |
| Verification state | Keep a map from local or formal IDs to symbolic values, a separate snapshot for entry formals, and a path condition. A verification condition carries its kind, source location, hypotheses, goal, and source names for counterexample reporting. |
| Specialization registry | Key entries by `(class_id, closed_type_args)`. Record the substituted parent, layout, pointer map, vtable, and canonical reflection name. Cache reflective-call eligibility by specialized implementation. |

### Verification algorithm

1. **Resolve and type-check.** Register all headers before resolving bodies. Reject cycles in the named inheritance graph. Resolve parent applications and inherited members, then type-check methods and lemmas with their type parameters abstract. Check proof-expression sorts separately from executable expressions. Process the lemma dependency graph in topological order and diagnose a cycle at its call sites.
2. **Normalize specifications.** Use binding IDs and capture-avoiding substitution for type arguments, refinement binders, and lemma actuals. Build each method's effective contract, including inherited clauses and refinements. Generate override obligations before any proof syntax is erased.
3. **Walk control flow.** Start a method under its effective precondition with fresh typed input symbols. Evaluate expressions in LO order, including short-circuit branches. A local write creates a new symbolic value and proves its refinement before installing the new binding. On branches, fork the state with the guard or its negation. Treat each field read as a fresh value of its declared type so updates through aliases cannot leave a stale fact about the field.
4. **Check calls and exits.** For an ordinary call, evaluate receiver and arguments once, prove the selected specification's precondition, and introduce a fresh typed result on the normal-return edge. Add the instantiated postcondition there. Recursive methods may use their contracts under this partial-correctness rule. At `return`, prove the postcondition with the entry snapshot and actual result. Dynamic `invoke` contributes the validated result type to the verifier.
5. **Check proof statements and lemmas.** An assertion adds its formula after proof. A lemma use proves the instantiated precondition, then adds its checked conclusion. Verify the lemma itself with fresh symbolic parameters and its preconditions as hypotheses. Execute its proof steps in order and prove its `ensures` clauses at the end of the block.
6. **Cut loops with their invariant.** Prove the invariant on entry. At the symbolic loop head, give every local the loop may assign a fresh typed value, retain established type refinements, and assume the invariant. Verify the guard in that state, prove the invariant on each back edge, and use its false branch for ordinary loop exit. Carry `break` paths to the exit and handle returns on their own edges. An omitted invariant is `true`.
7. **Discharge and report.** Query satisfiability of `hypotheses & !goal`. Accept `unsat`, report the failed obligation and relevant model values for `sat`, and report an unresolved obligation for `unknown` or timeout. Models from conservative abstraction are candidate counterexamples. A failed or unresolved required obligation blocks code generation. Keep effective contracts through specialization to compute reflection eligibility. Erase lemmas, proof steps, invariants, contracts, and refinement predicates before handing the specialized program to the back end.

Use Boolean terms, signed 32-bit bit vectors, and uninterpreted sorts and functions as the initial SMT theory. Each unbounded type parameter is abstract in its own well-sorted formulas. Use a common reference sort for nominal classes, so upcasts preserve identity. Add only class-membership facts justified by typing, null checks, allocations, or type tests and by ancestry valid under the current substitution. Distinct abstract parameter names may later receive identical arguments. A negative type-test fact must come from program behavior or a provably disjoint type, never from such a name difference.

Encode machine operations with LiveOak's semantics. For example, `2147483647 + 1` wraps to `-2147483648`. When lowering executable division or remainder, encode the specified zero-divisor cases as well. The first formula grammar concentrates on equality, comparisons, and basic arithmetic. This keeps query encoding small while still allowing machine-arithmetic properties and generic lemmas. [LiveOak integer semantics](https://www.cs.utexas.edu/~sidchat/cs378h/LO-language-reference.pdf#page=15) · [SMT-LIB bit vectors](https://smt-lib.org/theories-FixedSizeBitVectors.shtml)

### Specialization and reflection

Collect closed runtime class applications from nongeneric class declarations and concrete types named in runtime declarations or expressions, including the type operand of a reflection operation. Visit each instance's instantiated parent and runtime type dependencies. Reserve each key before descending so a recursive field such as `Node[T] next` can reuse its descriptor. For this first version, reject a distinct instance of a template reached on the same dependency path if its arguments have greater maximum nesting depth. Report the path, such as `Grow[int]` to `Grow[Box[int]]`. This conservative check bounds expansion while allowing ordinary self-references and nested types named directly in source.

Each closed instance gets the existing parent-first layout and virtual slots, using the substituted field and signature types. Generate descriptors and GC maps for those concrete types. Publish names such as `Box[int]` to `ReflectInfo.class_name()` and to the existing class-name registry. The parent query reports the canonical instantiated parent name. A string passed to `allocate` or `new_instance` resolves through that registry, which contains the specializations collected at compile time. Casts, type tests, and field access use the concrete descriptor and existing typed validation. [LO-5 generics briefing](https://www.cs.utexas.edu/~sidchat/cs378h/lo5-feature-briefings.pdf#page=8) · [Reflection metadata emitter](../compiler/src/ir/reflect_metadata.rs)

The existing `lo_reflect_method` resolves a receiver's actual method record and validates its return tag, argument count, and parameter tags before handing back the code cell. Add an eligibility flag to `MethodMeta` and emit it alongside the selected implementation. Set it when the implementation's effective precondition is proved for all well-typed receivers and arguments of that specialization, including each parameter refinement. An unresolved eligibility query leaves the flag clear. A clear flag produces exit status `140` and `lo_reflect: method precondition requires a static call` after the existing checks and before the runtime hands back the cell. Synchronize the compiler's serialized record and the runtime's offset and size checks. Field reflection continues to use plain field type tags, and constructor-free `allocate` supplies each concrete field's LO default. [Runtime reflection validator](../rust/src/reflect.rs)

## Example programs

### Generic lemma and two class specializations

Accepts and returns `0`. The verifier checks `EqualitySymmetric` and `Echo[T].choose` once with `T` abstract. At the two ordinary calls it proves the instantiated preconditions and uses both return guarantees.

```text
@proof lemma EqualitySymmetric[T](T a, T b)
    requires a = b;
    ensures b = a;
{}

class Echo[T]() {
    T choose(T expected, T actual) @proof contract {
        requires expected = actual;
        ensures \result = expected;
    } {
        @proof use EqualitySymmetric[T](expected, actual);
        return actual;
    }
}

class Main() {
    int main() {
        Echo[int] ints;
        Echo[bool] bools;
        int n;
        bool b;
        ints = new Echo[int]();
        bools = new Echo[bool]();
        n = ints.choose(7, 7);
        b = bools.choose(true, true);
        @proof assert n = 7 & b;
        return 0;
    }
}
```

### Loop invariant and refined local

Accepts and returns `0`. The default value of `i` establishes its refinement. A positive signed `i` stays nonnegative after subtracting one, and the invariant and false guard imply `i = 0` on loop exit.

```text
class Main() {
    int countdown(int n) @proof contract {
        requires n >= 0;
        ensures \result = 0;
    } {
        @proof refine(int v : v >= 0) i;
        i = n;
        while ((i > 0)) @proof invariant(i >= 0) {
            i = (i - 1);
        }
        return i;
    }

    int main() { return this.countdown(5); }
}
```

### Rejected override of a generic parent

```text
class Meter[T]() {
    T echo(T n) @proof contract { ensures \result = n; } {
        return n;
    }
}

class PositiveMeter extends Meter[int]() [
    PositiveMeter() { super(); }
] {
    int echo(@proof refine(int v : v > 0) n) @proof contract {
        ensures \result = n;
    } {
        return n;
    }
}

class Main() {
    int main() {
        Meter[int] m;
        m = new PositiveMeter();
        return m.echo(0);
    }
}
```

Substituting `T = int` yields the same underlying `int echo(int)` signature on both methods. The return condition also matches. The refined parameter makes the child's precondition `n > 0`. Reject the override at its declaration. One counterexample is `n = 0`, which the call in `Main` can pass through a `Meter[int]` reference.

### Reflective construction, write, and invocation

Under the proposed design, native execution prints `Box[int]` and exits with status `42`. The type operand of `new_instance` requests the concrete specialization, and the implicit constructor takes one `int`. The reflective write targets the concrete `int` field. The effective precondition of `read` is `true`, so it is eligible for invocation.

```text
class Box[T](T value;) {
    T read() { return value; }
}

class Main() {
    int main() {
        Box[int] b;
        ReflectInfo info;
        b = new_instance(Box[int], "Box[int]", 41);
        setfield(int, b, "value", 42);
        info = reflect(b);
        out.print_string(info.class_name());
        out.println();
        return invoke(int, b, "read");
    }
}
```

For the negative case, add an `int repeat(int n)` method to `Box[T]` with `requires n > 0` and a body of `return n;`. Change `Main` to return `invoke(int, b, "repeat", 1)`. The program passes static type checking and hits the runtime eligibility check before entering `repeat`. A direct `b.repeat(1)` call passes its static obligation.

## Conformance cases

| Case | Expected result |
| --- | --- |
| A generic class or lemma used with a missing type argument | Reject at the application and report its arity. |
| Assign `Box[Dog]` to `Box[Animal]`, where both are available and `Dog extends Animal` | Reject the assignment. A declared `DogBox extends Box[Dog]` is assignable to `Box[Dog]`. |
| `@proof lemma Increase(int n) ensures (n + 1) > n; {}` | Reject the conclusion with `n = 2147483647`. |
| Two lemmas use each other | Reject the dependency cycle before checking either conclusion. |
| A refined `int` local requires a strictly positive value but receives the implicit default | Reject the initialization with `0`. |
| A runtime class requires `Grow[Box[T]]` while collecting `Grow[T]` | Report the expanding specialization with its dependency path. |
| An override preserves the parent's signature and precondition but returns less than the parent guarantees | Reject its postcondition implication against the parent. |
| Reflective lookup of the same method name on two specializations | Resolve the appropriate descriptor and validate its concrete parameter and return tags. |

## Reading path

1. Follow the `SkippingLemma` example to see how a lemma's contract becomes usable from a caller, then trace where each assumption is discharged. This is the model for `@proof use`. [Dafny, *Lemmas and Induction*](https://dafny.org/dafny/OnlineTutorial/Lemmas.html)
2. Work through the reduce-to-zero decorated program and its verification conditions. Compare its entry, preservation, and exit obligations with `countdown` above. [*Software Foundations*, *Hoare Logic, Part II*](https://softwarefoundations.cis.upenn.edu/plf-current/Hoare2.html)
3. Read the sections on implication and equality to see how an explicit proof assistant represents evidence. Reproduce reflexivity in Lean and compare its theorem statement with the generic lemma header here. [*Theorem Proving in Lean 4*, *Propositions and Proofs*](https://lean-lang.org/theorem_proving_in_lean4/Propositions-and-Proofs/) · [*Quantifiers and Equality*](https://lean-lang.org/theorem_proving_in_lean4/Quantifiers-and-Equality/)
4. Read the definition of modular addition and signed comparison, then encode the failing `Increase` lemma with a bit-vector constant. This shows why the solver must model LiveOak's machine integers. [SMT-LIB, *FixedSizeBitVectors*](https://smt-lib.org/theories-FixedSizeBitVectors.shtml)
5. Read the introduction and the supertype-abstraction discussion. Apply the static-receiver rule to `Meter[int]`, and identify which implication would let the proof remain valid after dispatch. [Leavens and Naumann, *Behavioral Subtyping, Specification Inheritance, and Modular Reasoning*](https://www.cs.ucf.edu/~leavens/tech-reports/ISU/TR06-20/TR.pdf)
6. Read the description of Boogie's imperative commands and logical assertions. Trace how replacing writes with fresh values supports small verification queries with source locations. [Leino, *This is Boogie 2*](https://www.microsoft.com/en-us/research/publication/this-is-boogie-2-2/)
7. Follow the monomorphization collection example. In LiveOak, the corresponding worklist also collects concrete parents, field layouts, and reflection descriptors. [*Rust Compiler Development Guide*, *Monomorphization*](https://rustc-dev-guide.rust-lang.org/backend/monomorph.html)
