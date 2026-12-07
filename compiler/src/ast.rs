#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Int,
    Bool,
    String,
    Void,
    Class(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub classes: Vec<ClassDecl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Formal {
    pub declared_type: Type,
    pub identifier: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VarDecl {
    pub declared_type: Type,
    pub identifiers: Vec<String>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassDecl {
    pub class_name: String,
    pub extends: Option<String>,
    pub fields: Vec<VarDecl>,
    pub constructors: Vec<ConstructorDecl>,
    pub methods: Vec<MethodDecl>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstructorDecl {
    pub formals: Vec<Formal>,
    pub delegation: Option<ConstructorDelegation>,
    pub body: BodyScope,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MethodDecl {
    pub return_type: Type,
    pub method_name: String,
    pub formals: Vec<Formal>,
    pub body: MethodBody,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConstructorDelegation {
    ThisCall(Vec<Expr>, u32),
    SuperCall(Vec<Expr>, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum MethodBody {
    UserDefined(BodyScope),
    Io(IoOp),
    ReflectQuery,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IoOp {
    ReadInt,
    ReadBool,
    ReadString,
    Eof,
    PrintInt,
    PrintBool,
    PrintString,
    Println,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BodyScope {
    pub locals: Vec<VarDecl>,
    pub stmts: Vec<Stmt>,
    pub line: u32,
    /// The line of the closing `}`.
    pub end_line: u32,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::enum_variant_names)]
pub enum Stmt {
    Assign(String, Expr, u32),
    Return(Expr, u32),
    If(Expr, Vec<Stmt>, Vec<Stmt>, u32),
    While(Expr, Vec<Stmt>, u32),
    Break(u32),
    Empty(u32),
    CallStmt(MethodCall),
    /// P59: `invoke(void, e, n (, Actuals)?) ;`
    Invoke(ReflectInvoke),
    /// P58: checked reflective field assignment.
    SetField(ReflectField, Expr),
}

/// Shared operands of P55 and P58; the write value belongs to the statement.
#[derive(Debug, Clone, PartialEq)]
pub struct ReflectField {
    pub target: Type,
    pub receiver: Box<Expr>,
    pub name: Box<Expr>,
    pub line: u32,
}

/// P56 and P59 share one shape; the type checker picks the form from `target`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReflectInvoke {
    pub target: Type,
    pub receiver: Box<Expr>,
    pub name: Box<Expr>,
    pub actuals: Vec<Expr>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MethodCall {
    pub obj_name: ObjName,
    pub method_name: String,
    pub actuals: Vec<Expr>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(i32, u32),
    Bool(bool, u32),
    Str(String, u32),
    Var(String, u32),
    This(u32),
    Null(u32),
    New(String, Vec<Expr>, u32),
    /// P54: introspect the runtime class of a user object.
    Reflect(Box<Expr>, u32),
    /// P55: checked reflective field read.
    GetField(ReflectField),
    ReflectConstruct {
        target: Type,
        name: Box<Expr>,
        /// Some (including an empty list) selects a constructor by arity.
        /// None requests constructor-free allocation.
        actuals: Option<Vec<Expr>>,
        line: u32,
    },
    Call(MethodCall),
    /// P56: `invoke(T, e, n (, Actuals)?)` with a non-void T.
    ReflectInvoke(ReflectInvoke),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>, u32),
    Binop(Box<Expr>, Binop, Box<Expr>, u32),
    Unop(Unop, Box<Expr>, u32),
    Cast(Type, Box<Expr>, u32),
    InstanceOf(Box<Expr>, String, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ObjName {
    Var(String, u32),
    This(u32),
    Super(u32),
    Computed(Box<Expr>, u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Binop {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    And,
    Or,
    Lt,
    Gt,
    Eq,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unop {
    Not,
    Neg,
}
