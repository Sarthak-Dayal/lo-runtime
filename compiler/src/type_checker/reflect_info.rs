//! The LO-5 synthetic class is injected only when its type or `reflect` is used.
//! Its methods use ordinary method lookup and argument checking.
use crate::ast::*;

pub(super) const CLASS_NAME: &str = "ReflectInfo";

pub(super) fn inject(program: &mut Program) {
    if !program.classes.iter().any(uses_class) {
        return;
    }
    let signatures = [
        ("class_name", Type::String, 0),
        ("parent_name", Type::String, 0),
        ("field_count", Type::Int, 0),
        ("field_name", Type::String, 1),
        ("field_type", Type::String, 1),
        ("method_count", Type::Int, 0),
        ("method_name", Type::String, 1),
        ("method_return", Type::String, 1),
        ("method_arity", Type::Int, 1),
        ("method_param_type", Type::String, 2),
    ];
    program.classes.push(ClassDecl {
        class_name: CLASS_NAME.into(),
        extends: None,
        fields: vec![],
        constructors: vec![],
        methods: signatures
            .into_iter()
            .map(|(name, result, arity)| MethodDecl {
                method_name: name.into(),
                return_type: result,
                formals: ["i", "j"]
                    .into_iter()
                    .take(arity)
                    .map(|name| Formal {
                        declared_type: Type::Int,
                        identifier: name.into(),
                        line: 0,
                    })
                    .collect(),
                body: MethodBody::ReflectQuery,
                line: 0,
            })
            .collect(),
        line: 0,
    });
}

fn uses_type(ty: &Type) -> bool {
    matches!(ty, Type::Class(name) if name == CLASS_NAME)
}

fn uses_class(class: &ClassDecl) -> bool {
    class.extends.as_deref() == Some(CLASS_NAME)
        || class.fields.iter().any(|v| uses_type(&v.declared_type))
        || class.constructors.iter().any(|c| {
            c.formals.iter().any(|f| uses_type(&f.declared_type))
                || c.delegation.as_ref().is_some_and(|d| match d {
                    ConstructorDelegation::ThisCall(args, _)
                    | ConstructorDelegation::SuperCall(args, _) => args.iter().any(uses_expr),
                })
                || uses_body(&c.body)
        })
        || class.methods.iter().any(|m| {
            uses_type(&m.return_type)
                || m.formals.iter().any(|f| uses_type(&f.declared_type))
                || match &m.body {
                    MethodBody::UserDefined(body) => uses_body(body),
                    MethodBody::Io(_) | MethodBody::ReflectQuery => false,
                }
        })
}

fn uses_body(body: &BodyScope) -> bool {
    body.locals.iter().any(|v| uses_type(&v.declared_type)) || body.stmts.iter().any(uses_stmt)
}

fn uses_stmt(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Assign(_, value, _) | Stmt::Return(value, _) => uses_expr(value),
        Stmt::If(cond, yes, no, _) => uses_expr(cond) || yes.iter().chain(no).any(uses_stmt),
        Stmt::While(cond, body, _) => uses_expr(cond) || body.iter().any(uses_stmt),
        Stmt::CallStmt(call) => uses_call(call),
        Stmt::Invoke(call) => uses_invoke(call),
        Stmt::SetField(field, value) => uses_field(field) || uses_expr(value),
        Stmt::Break(_) | Stmt::Empty(_) => false,
    }
}

fn uses_call(call: &MethodCall) -> bool {
    matches!(&call.obj_name, ObjName::Computed(expr, _) if uses_expr(expr))
        || call.actuals.iter().any(uses_expr)
}

fn uses_invoke(call: &ReflectInvoke) -> bool {
    uses_type(&call.target)
        || uses_expr(&call.receiver)
        || uses_expr(&call.name)
        || call.actuals.iter().any(uses_expr)
}

fn uses_field(field: &ReflectField) -> bool {
    uses_type(&field.target) || uses_expr(&field.receiver) || uses_expr(&field.name)
}

fn uses_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Reflect(..) => true,
        Expr::GetField(field) => uses_field(field),
        Expr::New(name, args, _) => name == CLASS_NAME || args.iter().any(uses_expr),
        Expr::ReflectConstruct {
            target,
            name,
            actuals,
            ..
        } => {
            uses_type(target)
                || uses_expr(name)
                || actuals
                    .as_ref()
                    .is_some_and(|args| args.iter().any(uses_expr))
        }
        Expr::ReflectInvoke(call) => uses_invoke(call),
        Expr::Call(call) => uses_call(call),
        Expr::Ternary(cond, yes, no, _) => uses_expr(cond) || uses_expr(yes) || uses_expr(no),
        Expr::Binop(lhs, _, rhs, _) => uses_expr(lhs) || uses_expr(rhs),
        Expr::Unop(_, operand, _) => uses_expr(operand),
        Expr::Cast(ty, operand, _) => uses_type(ty) || uses_expr(operand),
        Expr::InstanceOf(operand, name, _) => name == CLASS_NAME || uses_expr(operand),
        Expr::Num(..)
        | Expr::Bool(..)
        | Expr::Str(..)
        | Expr::Var(..)
        | Expr::This(_)
        | Expr::Null(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser, type_checker};
    use type_checker::{ErrorCode, TypedMethodBody, TypedStmt};

    fn check(
        source: &str,
    ) -> Result<(type_checker::TypedProgram, type_checker::ClassTable), type_checker::TypeError>
    {
        let tokens = lexer::tokenize(source).unwrap();
        type_checker::check_program(parser::parse_program(&tokens).unwrap())
    }

    fn with_body(body: &str) -> String {
        format!("class Box (int count;) {{ }} class Main () {{ int main() {{ {body} }} }}")
    }

    fn error(source: &str, expected: ErrorCode) {
        match check(source) {
            Err(error) => assert_eq!(error.code, expected, "{}", error.message),
            Ok(_) => panic!("expected {expected:?}"),
        }
    }

    #[test]
    fn reflection_queries_use_ordinary_method_type_checking() {
        let source = with_body(
            r#"
            Box b; ReflectInfo info; String s; int n;
            b = new Box(2); info = reflect(b);
            s = info.class_name(); s = info.parent_name();
            n = info.field_count(); s = info.field_name(0); s = info.field_type(0);
            n = info.method_count(); s = info.method_name(0); s = info.method_return(0);
            n = info.method_arity(0); s = info.method_param_type(0, 0);
            return n;
        "#,
        );
        let (typed, table) = check(&source).unwrap();
        assert!(typed.reflection.reflect && typed.reflection.reflect_info);
        assert_eq!(
            table.get(CLASS_NAME).unwrap().kind,
            type_checker::ClassKind::Preamble
        );
        error(
            &with_body("ReflectInfo r; return r.field_name(true);"),
            ErrorCode::EActualTypeMismatch,
        );
        error(
            &with_body("ReflectInfo r; return r.method_arity();"),
            ErrorCode::EArityMismatch,
        );
    }

    #[test]
    fn field_access_checks_types_but_defers_member_lookup() {
        let (typed, _) = check(&with_body(
            r#"
            Box b; String name;
            name = "not_a_declared_field";
            setfield(int, b, name, 4);
            return getfield(int, b, name);
        "#,
        ))
        .unwrap();
        assert!(typed.reflection.getfield && typed.reflection.setfield);
        assert!(!typed.reflection.reflect_info);
        let main = typed
            .classes
            .iter()
            .find(|c| c.class_name == "Main")
            .unwrap();
        let TypedMethodBody::UserDefined { stmts, .. } = &main.methods[0].body else {
            panic!()
        };
        let TypedStmt::SetField(field, _) = &stmts[1] else {
            panic!()
        };
        assert_eq!(field.target, Type::Int);
        assert_eq!(stmts[1].line(), 4);
    }

    #[test]
    fn field_access_reports_specified_diagnostics() {
        for (body, code) in [
            (
                "Box b; return getfield(void, b, \"x\");",
                ErrorCode::EReflectTargetType,
            ),
            (
                "Box b; setfield(void, b, \"x\", 0); return 0;",
                ErrorCode::EReflectTargetType,
            ),
            (
                "Box b; setfield(int, b, \"x\", true); return 0;",
                ErrorCode::EReflectValueType,
            ),
            (
                "Box b; setfield(int, b, \"x\", null); return 0;",
                ErrorCode::EReflectValueType,
            ),
            (
                "Box b; return getfield(int, b, 1);",
                ErrorCode::ETypeMismatch,
            ),
            (
                "Box b; return getfield(Missing, b, \"x\");",
                ErrorCode::EUnknownClass,
            ),
            (
                "return getfield(int, out, \"x\");",
                ErrorCode::EReflectReceiverType,
            ),
            (
                "return (reflect(1)).field_count();",
                ErrorCode::EReflectReceiverType,
            ),
            (
                "ReflectInfo r; return (reflect(r)).field_count();",
                ErrorCode::EReflectReceiverType,
            ),
        ] {
            error(&with_body(body), code);
        }
    }

    #[test]
    fn reference_writes_allow_subtypes_and_null_but_not_downcasts() {
        let prefix =
            "class Parent () { } class Child extends Parent () [ Child() { super(); } ] { }";
        let source = |body: &str| format!("{prefix} class Main () {{ int main() {{ {body} }} }}");
        check(&source(
            r#"Parent p; Child c;
            setfield(Parent, p, "next", c);
            setfield(Child, p, "next", null);
            p = getfield(Parent, p, "next"); return 0;"#,
        ))
        .unwrap();
        error(
            &source(r#"Parent p; setfield(Child, p, "next", p); return 0;"#),
            ErrorCode::EReflectValueType,
        );
    }

    #[test]
    fn reflect_info_is_reserved_nonconstructible_and_nonextensible() {
        error(
            "class ReflectInfo () { } class Main () { int main() { return 0; } }",
            ErrorCode::EReservedClassName,
        );
        error(
            &with_body("ReflectInfo r; r = new ReflectInfo(); return 0;"),
            ErrorCode::EReflectReservedClass,
        );
        error("class Bad extends ReflectInfo () [ Bad() { super(); } ] { } class Main () { int main() { return 0; } }", ErrorCode::EReflectReservedClass);
        error(
            &with_body("Box b; ReflectInfo r; b = r; return 0;"),
            ErrorCode::EAssignTypeMismatch,
        );
        check(&with_body("ReflectInfo r; r = null; return 0;")).unwrap();
    }

    #[test]
    fn preamble_is_gated_including_nested_and_type_only_uses() {
        let (plain, table) = check(&with_body("return 0;")).unwrap();
        assert!(!plain.reflection.any());
        assert!(!table.class_exists(CLASS_NAME));
        for body in [
            "ReflectInfo r; r = null; return 0;",
            "return (reflect(null)).field_count();",
            "if (true) { ReflectInfo r; r = null; } else { ; } return 0;",
        ] {
            let (typed, table) = check(&with_body(body)).unwrap();
            assert!(typed.reflection.reflect_info);
            assert!(table.class_exists(CLASS_NAME));
        }
        let (typed, _) = check("class Box () { ReflectInfo info(ReflectInfo r) { return r; } } class Main () { int main() { return 0; } }").unwrap();
        assert!(typed.reflection.reflect_info);
    }

    #[test]
    fn getfield_lowers_and_setfield_still_fails_before_ir_generation() {
        for (body, lowers) in [
            ("Box b; return getfield(int, b, \"count\");", true),
            ("Box b; setfield(int, b, \"count\", 3); return 0;", false),
        ] {
            let (typed, table) = check(&with_body(body)).unwrap();
            let result = crate::ir::lower::lower_program(
                &typed,
                &table,
                crate::layout::NATIVE,
                crate::ir::DebugMode::default(),
            );
            if lowers {
                assert!(result.is_ok());
            } else {
                assert!(
                    matches!(result, Err(message) if message.contains("E_REFLECT_UNIMPLEMENTED"))
                );
            }
        }
    }

    #[test]
    fn new_keywords_are_reserved_and_field_forms_have_fixed_arity() {
        for keyword in ["reflect", "getfield", "setfield"] {
            let tokens = lexer::tokenize(&with_body(&format!("int {keyword}; return 0;"))).unwrap();
            let error = parser::parse_program(&tokens).unwrap_err();
            assert_eq!(error.code, parser::ErrorCode::EReservedKeywordAsIdentifier);
        }
        for body in [
            "return reflect(null, 1);",
            "return getfield(int, null);",
            "return getfield(int, null, \"x\", 1);",
            "setfield(int, null, \"x\"); return 0;",
            "return setfield(int, null, \"x\", 1);",
        ] {
            let tokens = lexer::tokenize(&with_body(body)).unwrap();
            assert!(parser::parse_program(&tokens).is_err());
        }
    }
}
