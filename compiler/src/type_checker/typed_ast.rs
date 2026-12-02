use crate::ast::{Binop, IoOp, Type, Unop};

// ---------------------------------------------------------------------------
// Typed AST
//
// Deliberately does not borrow ast::Formal/VarDecl for its own fields/params —
// both are stored here as flattened `TypedVar`s, one per name. That decouples
// this tree from however the parser's own field/param types are named or
// shaped, which has already changed twice.
// ---------------------------------------------------------------------------

/// One named field, formal or local, with the line it was declared on.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedVar {
    pub name: String,
    pub ty: Type,
    pub line: u32,
}

pub struct TypedProgram {
    pub classes: Vec<TypedClassDecl>,
    pub reflection: ReflectionUses,
}

#[derive(Clone, Copy, Default)]
pub struct ReflectionUses {
    pub allocate: bool,
    pub new_instance: bool,
    pub invoke: bool,
    pub reflect: bool,
    pub getfield: bool,
    pub setfield: bool,
    /// Includes type-only uses, so targets without ReflectInfo reject them too.
    pub reflect_info: bool,
}

impl ReflectionUses {
    pub fn any(self) -> bool {
        self.allocate
            || self.new_instance
            || self.invoke
            || self.reflect
            || self.getfield
            || self.setfield
            || self.reflect_info
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ClassKind {
    User,
    Preamble,
}

pub struct TypedClassDecl {
    pub class_name: String,
    pub kind: ClassKind,
    pub extends: Option<String>,
    pub fields: Vec<TypedVar>,
    pub constructors: Vec<TypedConstructor>,
    pub methods: Vec<TypedMethodDecl>,
    pub line: u32,
}

pub enum TypedConstructor {
    Explicit {
        formals: Vec<TypedVar>,
        delegation: Option<TypedDelegation>,
        locals: Vec<TypedVar>,
        stmts: Vec<TypedStmt>,
        line: u32,
        /// The line of the body's closing `}`.
        end_line: u32,
    },
    /// `this.field_i = formal_i`, in field order — synthesized once here so
    /// downstream consumers don't each have to re-derive what an implicit
    /// constructor does. No `line`: unlike `Explicit`, this has no source
    /// constructor to point at.
    Implicit { fields: Vec<TypedVar> },
}

pub enum TypedDelegation {
    ThisCall { actuals: Vec<TypedExpr>, line: u32 },
    SuperCall { actuals: Vec<TypedExpr>, line: u32 },
}

pub struct TypedMethodDecl {
    pub method_name: String,
    pub return_type: Type,
    pub formals: Vec<TypedVar>,
    pub body: TypedMethodBody,
    pub line: u32,
    /// The line of the body's closing `}` (`GENERATED_LINE` for IO methods).
    pub end_line: u32,
}

pub enum TypedMethodBody {
    UserDefined {
        locals: Vec<TypedVar>,
        stmts: Vec<TypedStmt>,
    },
    Io(IoOp),
    ReflectQuery,
}

#[derive(Clone)]
pub enum BindingInfo {
    Local(Type),
    Formal(Type),
    Field {
        owner: String,
        ty: Type,
    },
    /// `in`/`out`/`err` — the program-scope names the preamble binds. Not a
    /// field of any class, so distinct from `Field` rather than faked as one.
    Prebound(Type),
}

impl BindingInfo {
    pub fn ty(&self) -> &Type {
        match self {
            BindingInfo::Local(t) | BindingInfo::Formal(t) | BindingInfo::Prebound(t) => t,
            BindingInfo::Field { ty, .. } => ty,
        }
    }
}

pub enum TypedStmt {
    Assign {
        target: String,
        binding: BindingInfo,
        value: TypedExpr,
        line: u32,
    },
    Return(TypedExpr, u32),
    If(TypedExpr, Vec<TypedStmt>, Vec<TypedStmt>, u32),
    While(TypedExpr, Vec<TypedStmt>, u32),
    Break(u32),
    Empty(u32),
    /// No `line`: `TypedMethodCall` already carries one.
    CallStmt(TypedMethodCall),
    /// P59: a void reflective call.
    Invoke(TypedReflectInvoke),
    SetField(TypedReflectField, TypedExpr),
}

/// P55 and P58 share a checked receiver, field name, and requested type.
pub struct TypedReflectField {
    pub target: Type,
    pub receiver: Box<TypedExpr>,
    pub name: Box<TypedExpr>,
    pub line: u32,
}

/// P56 and P59. Argument types for runtime validation come from each actual.
pub struct TypedReflectInvoke {
    pub target: Type,
    pub receiver: Box<TypedExpr>,
    pub name: Box<TypedExpr>,
    pub actuals: Vec<TypedExpr>,
    pub line: u32,
}

impl TypedStmt {
    /// The line the statement starts on; a call statement's is its call's.
    pub fn line(&self) -> u32 {
        match self {
            TypedStmt::Assign { line, .. } => *line,
            TypedStmt::Return(_, line)
            | TypedStmt::If(_, _, _, line)
            | TypedStmt::While(_, _, line)
            | TypedStmt::Break(line)
            | TypedStmt::Empty(line) => *line,
            TypedStmt::CallStmt(call) => call.line,
            TypedStmt::Invoke(invoke) => invoke.line,
            TypedStmt::SetField(field, _) => field.line,
        }
    }
}

pub struct TypedMethodCall {
    pub obj_name: TypedObjName,
    pub method_name: String,
    pub resolution: MethodResolution,
    pub actuals: Vec<TypedExpr>,
    pub return_type: Type,
    pub line: u32,
}

/// How a call's target is found at runtime — distinct from `r.m()` and
/// `super.m()` having different resolution semantics (static-type virtual
/// dispatch vs. resolving from the nearest ancestor that declares the
/// method), and from a built-in IO operation having no vtable slot at all.
pub enum MethodResolution {
    Virtual { static_class: String },
    Super { declaring_class: String },
    Io { op: IoOp },
}

pub enum TypedObjName {
    This(String, u32),
    /// The declaring class lives on the enclosing `TypedMethodCall`'s
    /// `MethodResolution::Super`.
    Super(u32),
    Var {
        name: String,
        binding: BindingInfo,
        line: u32,
    },
    Computed(Box<TypedExpr>, u32),
}

pub enum TypedExpr {
    Num(i32, u32),
    Bool(bool, u32),
    Str(String, u32),
    /// No `Type` field — `null` has none of its own; every consumer already
    /// has the surrounding context's type (assignment target, cast target,
    /// ternary LCA) when it needs one.
    Null(u32),
    This(String, u32),
    Var {
        name: String,
        binding: BindingInfo,
        line: u32,
    },
    New {
        class: String,
        actuals: Vec<TypedExpr>,
        line: u32,
    },
    Reflect(Box<TypedExpr>, u32),
    GetField(TypedReflectField),
    ReflectConstruct {
        class: String,
        name: Box<TypedExpr>,
        actuals: Option<Vec<TypedExpr>>,
        line: u32,
    },
    /// No `line`: `TypedMethodCall` already carries one.
    Call(TypedMethodCall),
    /// P56: a non-void reflective call.
    ReflectInvoke(TypedReflectInvoke),
    /// `ty: None` iff both branches are `null` — like `TypedExpr::Null`, no
    /// type of its own; the surrounding context (assignment target, cast,
    /// enclosing ternary) resolves it.
    Ternary {
        cond: Box<TypedExpr>,
        then_branch: Box<TypedExpr>,
        else_branch: Box<TypedExpr>,
        ty: Option<Type>,
        line: u32,
    },
    Binop {
        lhs: Box<TypedExpr>,
        op: Binop,
        rhs: Box<TypedExpr>,
        ty: Type,
        line: u32,
    },
    Unop {
        op: Unop,
        operand: Box<TypedExpr>,
        ty: Type,
        line: u32,
    },
    Cast {
        target: Type,
        operand: Box<TypedExpr>,
        direction: CastDirection,
        line: u32,
    },
    InstanceOf {
        operand: Box<TypedExpr>,
        class: String,
        line: u32,
    },
}

impl TypedExpr {
    /// The expression's static type. `None` for `null` and for a ternary whose
    /// branches are both `null`: those take their type from the context.
    pub fn ty(&self) -> Option<Type> {
        match self {
            TypedExpr::Null(_) | TypedExpr::Ternary { ty: None, .. } => None,
            TypedExpr::Num(..) => Some(Type::Int),
            TypedExpr::Bool(..) | TypedExpr::InstanceOf { .. } => Some(Type::Bool),
            TypedExpr::Str(..) => Some(Type::String),
            TypedExpr::This(class, _)
            | TypedExpr::New { class, .. }
            | TypedExpr::ReflectConstruct { class, .. } => Some(Type::Class(class.clone())),
            TypedExpr::Var { binding, .. } => Some(binding.ty().clone()),
            TypedExpr::Call(call) => Some(call.return_type.clone()),
            TypedExpr::Reflect(..) => Some(Type::Class("ReflectInfo".into())),
            TypedExpr::GetField(field) => Some(field.target.clone()),
            TypedExpr::ReflectInvoke(invoke) => Some(invoke.target.clone()),
            TypedExpr::Ternary { ty: Some(ty), .. }
            | TypedExpr::Binop { ty, .. }
            | TypedExpr::Unop { ty, .. } => Some(ty.clone()),
            TypedExpr::Cast { target, .. } => Some(target.clone()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CastDirection {
    Upcast,
    Downcast,
    /// The operand is the literal `null` — always succeeds, no runtime check.
    Null,
}
