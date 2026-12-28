//! A deterministic text form of the typed kernel AST, for goldens and `--dump` style inspection.
//! Every expression prints with its type (`?` when declarations do not decide it).

use super::ast::*;
use std::fmt::Write;

/// Print every unit, in the order the front end checked them.
pub fn dump(units: &[KUnit]) -> String {
    let mut out = String::new();
    for u in units {
        unit(&mut out, u);
    }
    out
}

fn ty(t: &Option<KType>) -> String {
    t.as_ref()
        .map(|t| t.to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn unit(out: &mut String, u: &KUnit) {
    let kind = match u.kind {
        UnitKind::Kernel => "kernel",
        UnitKind::Tile => "tile",
        UnitKind::Device => "device",
    };
    let params: Vec<String> = u
        .params
        .iter()
        .map(|p| {
            let access = match p.access {
                Access::Read => "read",
                Access::Written => "written",
                Access::Unknown => "unknown",
            };
            format!("{}: {} [{access}]", p.name, ty(&p.ty))
        })
        .collect();
    let _ = write!(out, "{kind} {}({})", u.name, params.join(", "));
    if u.ret.is_some() {
        let _ = write!(out, " -> {}", ty(&u.ret));
    }
    out.push('\n');
    block(out, &u.body, 1);
    out.push('\n');
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn block(out: &mut String, stmts: &[KStmt], depth: usize) {
    for s in stmts {
        stmt(out, s, depth);
    }
}

fn stmt(out: &mut String, s: &KStmt, depth: usize) {
    indent(out, depth);
    match s {
        KStmt::Let {
            name,
            mutable,
            ty: t,
            value,
        } => {
            let m = if *mutable { "mut " } else { "" };
            let _ = writeln!(out, "let {m}{name}: {} = {}", ty(t), expr(value));
        }
        KStmt::Assign { target, op, value } => {
            let _ = writeln!(
                out,
                "{} {}= {}",
                expr(target),
                op.as_deref().unwrap_or(""),
                expr(value)
            );
        }
        KStmt::If { cond, then, els } => {
            let _ = writeln!(out, "if {}", expr(cond));
            block(out, then, depth + 1);
            if let Some(e) = els {
                indent(out, depth);
                out.push_str("else\n");
                block(out, e, depth + 1);
            }
        }
        KStmt::For {
            var,
            start,
            end,
            inclusive,
            body,
        } => {
            let range = if *inclusive { "..=" } else { ".." };
            let _ = writeln!(out, "for {var} in {}{range}{}", expr(start), expr(end));
            block(out, body, depth + 1);
        }
        KStmt::Match { value, arms } => {
            let _ = writeln!(out, "match {}", expr(value));
            for (p, body) in arms {
                indent(out, depth + 1);
                let _ = writeln!(out, "{} =>", pat(p));
                block(out, body, depth + 2);
            }
        }
        KStmt::Expr(e) => {
            let _ = writeln!(out, "{}", expr(e));
        }
        KStmt::Return(Some(e)) => {
            let _ = writeln!(out, "return {}", expr(e));
        }
        KStmt::Return(None) => out.push_str("return\n"),
        KStmt::Break => out.push_str("break\n"),
        KStmt::Continue => out.push_str("continue\n"),
    }
}

fn pat(p: &KPat) -> String {
    match p {
        KPat::Wildcard => "_".to_string(),
        KPat::Literal(l) => l.clone(),
        KPat::Variant(e, v) => format!("{e}::{v}"),
        KPat::Or(ps) => ps.iter().map(pat).collect::<Vec<_>>().join(" | "),
    }
}

/// `(form : type)`.
fn expr(e: &KExpr) -> String {
    let body = match &e.kind {
        KExprKind::Lit(l) => l.clone(),
        KExprKind::Var(n) => n.clone(),
        KExprKind::Const(n) => format!("const {n}"),
        KExprKind::Binary(op, l, r) => format!("{} {op} {}", expr(l), expr(r)),
        KExprKind::Unary(op, x) => format!("{op}{}", expr(x)),
        KExprKind::Index(b, i) => format!("{}[{}]", expr(b), expr(i)),
        KExprKind::Field(b, f) => format!("{}.{f}", expr(b)),
        KExprKind::Call(callee, name, args) => {
            let tag = match callee {
                Callee::Builtin => "builtin",
                Callee::Device => "device",
            };
            format!(
                "{tag} {name}({})",
                args.iter().map(expr).collect::<Vec<_>>().join(", ")
            )
        }
        KExprKind::Cast(x) => format!("{} as {}", expr(x), ty(&e.ty)),
        KExprKind::Variant(en, v) => format!("{en}::{v}"),
        KExprKind::StructLit(name, fields) => {
            let fs: Vec<String> = fields
                .iter()
                .map(|(n, v)| format!("{n}: {}", expr(v)))
                .collect();
            format!("{name} {{ {} }}", fs.join(", "))
        }
        KExprKind::ArrayLit(items) => format!(
            "[{}]",
            items.iter().map(expr).collect::<Vec<_>>().join(", ")
        ),
        KExprKind::Block(stmts) => format!("{{ {} statements }}", stmts.len()),
        KExprKind::Rejected => "<rejected>".to_string(),
    };
    format!("({body} : {})", ty(&e.ty))
}
