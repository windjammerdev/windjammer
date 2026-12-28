//! The kernel front end: finds the `@kernel`/`@tile` functions of a file and the device functions
//! they reach, checks them against the device subset and builds the typed kernel AST.
//!
//! Every decision reads a declaration: decorators decide what is a kernel, the kernel prelude
//! decides what is a builtin, the file's own items decide what is a device function, struct or
//! enum, and the intrinsic registry decides what panics. Written-ness comes from [`Facts`].

use super::ast::*;
use super::facts::Facts;
use super::prelude::Prelude;
use crate::intrinsics::Intrinsic;
use crate::parser::{
    BinaryOp, CompoundOp, DecoratorKind, EnumPatternBinding, EnumVariantData, Expression,
    FunctionDecl, Item, Literal, NodeSpan, Pattern, Program, SpanSnapshot, Statement, StructDecl,
    Type, UnaryOp,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A heap-allocated type or value in device code.
pub const HEAP: &str = "WJ0300";
/// A string type or literal in device code.
pub const STRING: &str = "WJ0301";
/// A trait object, `impl Trait`, closure or function pointer type in device code.
pub const TRAIT_OBJECT: &str = "WJ0302";
/// A call cycle among device functions.
pub const RECURSION: &str = "WJ0303";
/// A call that can panic in device code.
pub const PANIC: &str = "WJ0304";
/// A construct or call outside the device subset.
pub const NOT_DEVICE: &str = "WJ0305";

/// One rejection. `span` is present when the parser's span log was on (`wj check`).
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub code: &'static str,
    pub span: Option<NodeSpan>,
    /// 1-based fallback position (0 when unknown).
    pub line: usize,
    pub column: usize,
    pub message: String,
    pub label: String,
    pub help: String,
    pub note: String,
}

impl Finding {
    /// One-line form, for tests and logs.
    pub fn render(&self) -> String {
        let (l, c) = match self.span {
            Some(s) => (s.line, s.column),
            None => (self.line, self.column),
        };
        format!(
            "error[{}]: {} (at line {l}, column {c})\n  = help: {}",
            self.code, self.message, self.help
        )
    }
}

/// The typed kernel AST of a file and the rejections found while building it.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub units: Vec<KUnit>,
    pub findings: Vec<Finding>,
}

/// Does the file declare a `@kernel` or `@tile` function?
pub fn has_kernels(program: &Program<'_>) -> bool {
    program
        .items
        .iter()
        .any(|i| matches!(i, Item::Function { decl, .. } if is_entry(decl)))
}

fn is_entry(decl: &FunctionDecl<'_>) -> bool {
    DecoratorKind::Kernel.on(&decl.decorators) || DecoratorKind::Tile.on(&decl.decorators)
}

/// Check every kernel of `program` and the device functions it reaches.
pub fn check(program: &Program<'_>, spans: &SpanSnapshot, facts: Option<&Facts>) -> Output {
    if !has_kernels(program) {
        return Output::default();
    }
    let mut cx = Cx::new(program, spans, facts);
    let mut queue: VecDeque<String> = VecDeque::new();
    for item in &program.items {
        if let Item::Function { decl, .. } = item {
            if is_entry(decl) {
                queue.push_back(decl.name.clone());
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut units = Vec::new();
    while let Some(name) = queue.pop_front() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(decl) = cx.fns.get(&name).copied() else {
            continue;
        };
        let unit = cx.unit(decl);
        for (callee, _) in cx.calls.get(&name).into_iter().flatten() {
            queue.push_back(callee.clone());
        }
        units.push(unit);
    }
    cx.recursion(&units);
    Output {
        units,
        findings: cx.out,
    }
}

/// Why a type is outside the device subset.
enum Reject {
    Heap(String),
    Str,
    TraitObject(String),
    NotDevice(String),
}

/// Where a finding points.
#[derive(Clone, Copy)]
struct Site {
    span: Option<NodeSpan>,
    line: usize,
    column: usize,
}

impl Site {
    fn of_loc(span: Option<NodeSpan>, loc: &crate::parser::SourceLocation) -> Site {
        let (line, column) = loc.as_ref().map(|l| (l.line, l.column)).unwrap_or((0, 0));
        Site { span, line, column }
    }
}

struct Cx<'p, 'ast> {
    prelude: Prelude,
    structs: BTreeMap<String, &'p StructDecl<'ast>>,
    /// User enums: variants, or `None` when a variant carries a payload.
    enums: BTreeMap<String, Option<Vec<String>>>,
    fns: BTreeMap<String, &'p FunctionDecl<'ast>>,
    /// Where each function item starts: the fallback site for its signature.
    fn_locs: BTreeMap<String, crate::parser::SourceLocation>,
    externs: BTreeSet<String>,
    /// Module-level `const` items and their declared types.
    consts: BTreeMap<String, Type>,
    /// Module-level `static` items: host state that device code cannot reach.
    statics: BTreeSet<String>,
    spans: &'p SpanSnapshot,
    facts: Option<&'p Facts>,
    /// Caller -> (callee, call site), in source order.
    calls: BTreeMap<String, Vec<(String, Site)>>,
    current: String,
    env: Vec<(String, Option<KType>)>,
    out: Vec<Finding>,
}

impl<'p, 'ast> Cx<'p, 'ast> {
    fn new(program: &'p Program<'ast>, spans: &'p SpanSnapshot, facts: Option<&'p Facts>) -> Self {
        let mut cx = Cx {
            prelude: Prelude::load(),
            structs: BTreeMap::new(),
            enums: BTreeMap::new(),
            fns: BTreeMap::new(),
            fn_locs: BTreeMap::new(),
            externs: BTreeSet::new(),
            consts: BTreeMap::new(),
            statics: BTreeSet::new(),
            spans,
            facts,
            calls: BTreeMap::new(),
            current: String::new(),
            env: Vec::new(),
            out: Vec::new(),
        };
        for item in &program.items {
            match item {
                Item::Function { decl, .. } if decl.is_extern => {
                    cx.externs.insert(decl.name.clone());
                }
                Item::Function { decl, location } => {
                    cx.fns.insert(decl.name.clone(), decl);
                    cx.fn_locs.insert(decl.name.clone(), location.clone());
                }
                Item::Struct { decl, .. } => {
                    cx.structs.insert(decl.name.clone(), decl);
                }
                Item::Enum { decl, .. } => {
                    let unit = decl
                        .variants
                        .iter()
                        .all(|v| matches!(v.data, EnumVariantData::Unit));
                    cx.enums.insert(
                        decl.name.clone(),
                        unit.then(|| decl.variants.iter().map(|v| v.name.clone()).collect()),
                    );
                }
                Item::Const { name, type_, .. } => {
                    cx.consts.insert(name.clone(), type_.clone());
                }
                Item::Static { name, .. } => {
                    cx.statics.insert(name.clone());
                }
                _ => {}
            }
        }
        cx
    }

    fn report(
        &mut self,
        code: &'static str,
        at: Site,
        message: String,
        label: &str,
        help: &str,
        note: &str,
    ) {
        self.out.push(Finding {
            code,
            span: at.span,
            line: at.line,
            column: at.column,
            message,
            label: label.to_string(),
            help: help.to_string(),
            note: note.to_string(),
        });
    }

    fn not_device(&mut self, at: Site, what: &str, help: &str) {
        self.report(
            NOT_DEVICE,
            at,
            format!("{what} is not part of the device subset"),
            "not available in device code",
            help,
            "device code is scalars, fixed arrays and structs of them, `if`, counted `for`, payload-free `match` and calls to device functions",
        );
    }

    // ---------- types ----------

    fn classify(&self, t: &Type, depth: usize) -> Result<KType, Reject> {
        if let Some(s) = Scalar::of(t) {
            return Ok(KType::Scalar(s));
        }
        match t {
            Type::Array(inner, n) => Ok(KType::Array(Box::new(self.classify(inner, depth)?), *n)),
            Type::Reference(inner) | Type::MutableReference(inner) => self.classify(inner, depth),
            Type::String => Err(Reject::Str),
            Type::Vec(_) => Err(Reject::Heap(show(t))),
            Type::TraitObject(_)
            | Type::ImplTrait(_)
            | Type::ClosureTrait { .. }
            | Type::FunctionPointer { .. } => Err(Reject::TraitObject(show(t))),
            Type::Parameterized(name, args)
                if self.prelude.memory.contains(name) && args.len() == 1 =>
            {
                Ok(KType::Device(
                    name.clone(),
                    Box::new(self.classify(&args[0], depth)?),
                ))
            }
            Type::Parameterized(..) if t.builtin_container().is_some() => {
                Err(Reject::Heap(show(t)))
            }
            Type::Custom(name) if Type::builtin_container_of_custom_text(name).is_some() => {
                Err(Reject::Heap(show(t)))
            }
            Type::Custom(name) => self.named(name, depth),
            _ => Err(Reject::NotDevice(show(t))),
        }
    }

    fn named(&self, name: &str, depth: usize) -> Result<KType, Reject> {
        if let Some(decl) = self.structs.get(name) {
            if depth > 16
                || decl.is_extern
                || !decl.type_params.is_empty()
                || decl.tuple_fields.is_some()
            {
                return Err(Reject::NotDevice(name.to_string()));
            }
            for f in &decl.fields {
                self.classify(&f.field_type, depth + 1)?;
            }
            return Ok(KType::Struct(name.to_string()));
        }
        match self.enums.get(name) {
            Some(Some(_)) => return Ok(KType::Enum(name.to_string())),
            Some(None) => return Err(Reject::NotDevice(format!("{name} (an enum with payloads)"))),
            None => {}
        }
        if self.prelude.enums.contains_key(name) {
            return Ok(KType::Enum(name.to_string()));
        }
        Err(Reject::NotDevice(name.to_string()))
    }

    /// Classify a declared type, reporting a rejection at `at`.
    fn device_type(&mut self, t: &Type, at: Site) -> Option<KType> {
        match self.classify(t, 0) {
            Ok(k) => Some(k),
            Err(r) => {
                self.reject_type(r, at);
                None
            }
        }
    }

    fn reject_type(&mut self, r: Reject, at: Site) {
        match r {
            Reject::Heap(ty) => self.report(
                HEAP,
                at,
                format!("`{ty}` allocates on the heap, which device code cannot do"),
                "heap type in device code",
                "use a fixed-size array `[T; N]`, or a `Buffer<T>` parameter for device memory",
                "kernels run on the device, where there is no allocator",
            ),
            Reject::Str => self.report(
                STRING,
                at,
                "strings are not available in device code".to_string(),
                "a string in device code",
                "pass numbers, or a fixed-size array of codes, and format text on the host",
                "a string needs a heap allocation and text handling that the device does not have",
            ),
            Reject::TraitObject(ty) => self.report(
                TRAIT_OBJECT,
                at,
                format!("`{ty}` is dispatched at run time, which device code cannot do"),
                "dynamic dispatch in device code",
                "call a concrete device function, or choose between fixed cases with a payload-free enum and `match`",
                "device code has no vtables: every call is resolved at compile time",
            ),
            Reject::NotDevice(ty) => self.not_device(at, &format!("the type `{ty}`"), "use scalars, fixed-size arrays `[T; N]`, structs of those, or a `Buffer<T>` parameter"),
        }
    }

    /// The type a declaration gives, without reporting (the declaration reports its own problems).
    fn quiet_type(&self, t: &Type) -> Option<KType> {
        self.classify(t, 0).ok()
    }

    // ---------- units ----------

    fn unit(&mut self, decl: &'p FunctionDecl<'ast>) -> KUnit {
        self.current = decl.name.clone();
        self.env.clear();
        let kind = if DecoratorKind::Kernel.on(&decl.decorators) {
            UnitKind::Kernel
        } else if DecoratorKind::Tile.on(&decl.decorators) {
            UnitKind::Tile
        } else {
            UnitKind::Device
        };
        let fn_site = Site::of_loc(None, self.fn_locs.get(&decl.name).unwrap_or(&None));
        let written = self.facts.and_then(|f| f.written.get(&decl.name));
        let mut params = Vec::new();
        for (i, p) in decl.parameters.iter().enumerate() {
            let at = Site {
                span: self.spans.param(&decl.parameters, i),
                ..fn_site
            };
            let ty = self.device_type(&p.type_, at);
            let access = match written {
                Some(w) if w.contains(&p.name) => Access::Written,
                Some(_) => Access::Read,
                None => Access::Unknown,
            };
            self.env.push((p.name.clone(), ty.clone()));
            params.push(KParam {
                name: p.name.clone(),
                ty,
                access,
            });
        }
        let ret = decl
            .return_type
            .as_ref()
            .and_then(|t| self.device_type(t, fn_site));
        let body = self.block(&decl.body);
        KUnit {
            name: decl.name.clone(),
            kind,
            params,
            ret,
            body,
        }
    }

    fn block(&mut self, stmts: &[&'ast Statement<'ast>]) -> Vec<KStmt> {
        let depth = self.env.len();
        let out = stmts.iter().filter_map(|s| self.stmt(*s)).collect();
        self.env.truncate(depth);
        out
    }

    fn stmt_site(&self, s: &Statement<'_>) -> Site {
        Site::of_loc(self.spans.stmt(s), &s.location())
    }

    fn expr_site(&self, e: &Expression<'_>) -> Site {
        Site::of_loc(self.spans.expr(e), &e.location())
    }

    fn stmt(&mut self, s: &'ast Statement<'ast>) -> Option<KStmt> {
        match s {
            Statement::Let {
                pattern,
                mutable,
                type_,
                value,
                else_block,
                ..
            } => {
                let name = match pattern {
                    Pattern::Identifier(n) | Pattern::MutBinding(n) if else_block.is_none() => {
                        n.clone()
                    }
                    _ => {
                        self.not_device(
                            self.stmt_site(s),
                            "a destructuring `let`",
                            "bind one name per `let`",
                        );
                        let mut names = Vec::new();
                        bound_names(pattern, &mut names);
                        self.env.extend(names.into_iter().map(|n| (n, None)));
                        return None;
                    }
                };
                let declared = type_
                    .as_ref()
                    .map(|t| self.device_type(t, self.stmt_site(s)));
                let value = self.expr(value);
                let ty = match declared {
                    Some(d) => d,
                    None => value.ty.clone(),
                };
                self.env.push((name.clone(), ty.clone()));
                Some(KStmt::Let {
                    name,
                    mutable: *mutable || matches!(pattern, Pattern::MutBinding(_)),
                    ty,
                    value,
                })
            }
            Statement::Const {
                name, type_, value, ..
            } => {
                let ty = self.device_type(type_, self.stmt_site(s));
                let value = self.expr(value);
                self.env.push((name.clone(), ty.clone()));
                Some(KStmt::Let {
                    name: name.clone(),
                    mutable: false,
                    ty,
                    value,
                })
            }
            Statement::Assignment {
                target,
                value,
                compound_op,
                ..
            } => {
                let target = self.expr(target);
                let value = self.expr(value);
                Some(KStmt::Assign {
                    target,
                    op: compound_op.map(|o| compound_symbol(o).to_string()),
                    value,
                })
            }
            Statement::Return { value, .. } => Some(KStmt::Return(value.map(|v| self.expr(v)))),
            Statement::Expression { expr, .. } => Some(KStmt::Expr(self.expr(expr))),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                let cond = self.expr(condition);
                let then = self.block(then_block);
                let els = else_block.as_ref().map(|b| self.block(b));
                Some(KStmt::If { cond, then, els })
            }
            Statement::Match { value, arms, .. } => self.match_stmt(s, value, arms),
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                match (pattern, *iterable) {
                    (
                        Pattern::Identifier(var),
                        Expression::Range {
                            start,
                            end,
                            inclusive,
                            ..
                        },
                    ) => {
                        let start = self.expr(start);
                        let end = self.expr(end);
                        let depth = self.env.len();
                        self.env
                            .push((var.clone(), start.ty.clone().or_else(|| end.ty.clone())));
                        let body = self.block(body);
                        self.env.truncate(depth);
                        Some(KStmt::For {
                            var: var.clone(),
                            start,
                            end,
                            inclusive: *inclusive,
                            body,
                        })
                    }
                    _ => {
                        self.not_device(self.expr_site(iterable), "a `for` loop over a collection", "count over an index range, `for i in 0..n`, and index the array or buffer");
                        None
                    }
                }
            }
            Statement::While { condition, .. } => {
                self.not_device(self.expr_site(condition), "a `while` loop", "use a counted `for i in 0..n` loop with `break`, so the bound is visible to the compiler");
                None
            }
            Statement::Loop { .. } => {
                self.not_device(self.stmt_site(s), "an unbounded `loop`", "use a counted `for i in 0..n` loop with `break`, so the bound is visible to the compiler");
                None
            }
            Statement::Break { value: None, .. } => Some(KStmt::Break),
            Statement::Continue { .. } => Some(KStmt::Continue),
            Statement::Static { name, .. } => {
                self.not_device(
                    self.stmt_site(s),
                    "a `static`",
                    "keep device code to `let`, assignment, `if`, counted `for`, `match` and calls",
                );
                // already reported: its uses are not reported again as undeclared names
                self.env.push((name.clone(), None));
                None
            }
            Statement::Defer { .. } | Statement::Use { .. } | Statement::Break { .. } => {
                self.not_device(
                    self.stmt_site(s),
                    "this statement",
                    "keep device code to `let`, assignment, `if`, counted `for`, `match` and calls",
                );
                None
            }
        }
    }

    fn match_stmt(
        &mut self,
        s: &'ast Statement<'ast>,
        value: &'ast Expression<'ast>,
        arms: &'ast [crate::parser::MatchArm<'ast>],
    ) -> Option<KStmt> {
        let value = self.expr(value);
        let mut out = Vec::new();
        for arm in arms {
            let Some(pat) = self.pattern(&arm.pattern) else {
                self.not_device(
                    self.expr_site(arm.body),
                    "a `match` arm that binds a payload or a name",
                    "match payload-free enum variants or literals",
                );
                continue;
            };
            if arm.guard.is_some() {
                self.not_device(
                    self.stmt_site(s),
                    "a `match` guard",
                    "move the condition into an `if` inside the arm",
                );
                continue;
            }
            let body = match arm.body {
                Expression::Block { statements, .. } => self.block(statements),
                e => vec![KStmt::Expr(self.expr(e))],
            };
            out.push((pat, body));
        }
        Some(KStmt::Match { value, arms: out })
    }

    fn pattern(&self, p: &Pattern<'_>) -> Option<KPat> {
        match p {
            Pattern::Wildcard => Some(KPat::Wildcard),
            Pattern::Literal(l) => Some(KPat::Literal(literal_text(l))),
            Pattern::EnumVariant(name, EnumPatternBinding::None) => {
                let (e, v) = name.rsplit_once("::").unwrap_or(("", name.as_str()));
                Some(KPat::Variant(e.to_string(), v.to_string()))
            }
            Pattern::Or(ps) => ps
                .iter()
                .map(|q| self.pattern(q))
                .collect::<Option<Vec<_>>>()
                .map(KPat::Or),
            _ => None,
        }
    }

    // ---------- expressions ----------

    fn lookup(&self, name: &str) -> Option<&Option<KType>> {
        self.env
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, t)| t)
    }

    /// `Enum::Variant` of a declared payload-free enum (the file's or the prelude's).
    fn variant(&self, enum_name: &str, variant: &str) -> bool {
        let declared = match self.enums.get(enum_name) {
            Some(Some(vs)) => Some(vs),
            Some(None) => None,
            None => self.prelude.enums.get(enum_name),
        };
        declared.is_some_and(|vs| vs.iter().any(|v| v == variant))
    }

    fn expr(&mut self, e: &'ast Expression<'ast>) -> KExpr {
        match e {
            Expression::Literal { value, .. } => self.literal(e, value),
            Expression::Identifier { name, .. } => {
                if let Some(ty) = self.lookup(name) {
                    return KExpr::new(KExprKind::Var(name.clone()), ty.clone());
                }
                if let Some((en, v)) = name.rsplit_once("::") {
                    if self.variant(en, v) {
                        return KExpr::new(
                            KExprKind::Variant(en.to_string(), v.to_string()),
                            Some(KType::Enum(en.to_string())),
                        );
                    }
                }
                self.global(e, name)
            }
            Expression::Binary {
                left, op, right, ..
            } => {
                let l = self.expr(left);
                let r = self.expr(right);
                let ty = match op {
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::And
                    | BinaryOp::Or => Some(KType::Scalar(Scalar::Bool)),
                    BinaryOp::Shl | BinaryOp::Shr => l.ty.clone(),
                    _ => l.ty.clone().or_else(|| r.ty.clone()),
                };
                KExpr::new(
                    KExprKind::Binary(binary_symbol(*op).to_string(), Box::new(l), Box::new(r)),
                    ty,
                )
            }
            Expression::Unary { op, operand, .. } => {
                let inner = self.expr(operand);
                match op {
                    UnaryOp::Not | UnaryOp::Neg => {
                        let ty = inner.ty.clone();
                        KExpr::new(
                            KExprKind::Unary(
                                if *op == UnaryOp::Not { "!" } else { "-" }.to_string(),
                                Box::new(inner),
                            ),
                            ty,
                        )
                    }
                    // `&`/`*` carry no meaning on the device: the value itself
                    _ => inner,
                }
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => self.call(e, function, arguments),
            Expression::FieldAccess { object, field, .. } => {
                if let Expression::Identifier { name, .. } = *object {
                    if self.lookup(name).is_none() && self.variant(name, field) {
                        return KExpr::new(
                            KExprKind::Variant(name.clone(), field.clone()),
                            Some(KType::Enum(name.clone())),
                        );
                    }
                }
                let base = self.expr(object);
                let ty = match &base.ty {
                    Some(KType::Struct(s)) => self
                        .structs
                        .get(s)
                        .and_then(|d| d.fields.iter().find(|f| &f.name == field))
                        .and_then(|f| self.quiet_type(&f.field_type)),
                    _ => None,
                };
                KExpr::new(KExprKind::Field(Box::new(base), field.clone()), ty)
            }
            Expression::StructLiteral { name, fields, .. } => {
                let fields = fields
                    .iter()
                    .map(|(n, v)| (n.clone(), self.expr(v)))
                    .collect();
                let ty = self
                    .structs
                    .contains_key(name)
                    .then(|| KType::Struct(name.clone()));
                KExpr::new(KExprKind::StructLit(name.clone(), fields), ty)
            }
            Expression::Cast { expr, type_, .. } => {
                let inner = self.expr(expr);
                let ty = self.device_type(type_, self.expr_site(e));
                KExpr::new(KExprKind::Cast(Box::new(inner)), ty)
            }
            Expression::Index { object, index, .. } => {
                let base = self.expr(object);
                let idx = self.expr(index);
                let ty = match &base.ty {
                    Some(KType::Array(t, _)) | Some(KType::Device(_, t)) => Some((**t).clone()),
                    _ => None,
                };
                KExpr::new(KExprKind::Index(Box::new(base), Box::new(idx)), ty)
            }
            Expression::Array { elements, .. } => {
                let items: Vec<KExpr> = elements.iter().map(|x| self.expr(x)).collect();
                let ty = items
                    .first()
                    .and_then(|x| x.ty.clone())
                    .map(|t| KType::Array(Box::new(t), items.len()));
                KExpr::new(KExprKind::ArrayLit(items), ty)
            }
            Expression::Block {
                statements,
                is_unsafe: false,
                ..
            } => KExpr::new(KExprKind::Block(self.block(statements)), None),
            Expression::MapLiteral { .. } => {
                self.reject_type(Reject::Heap("a map literal".to_string()), self.expr_site(e));
                KExpr::rejected()
            }
            Expression::MacroInvocation { name, .. } => {
                match Intrinsic::from_macro_name(name) {
                    Some(Intrinsic::Vec) => {
                        self.reject_type(Reject::Heap(format!("{name}![..]")), self.expr_site(e))
                    }
                    Some(i) if panics(i) => self.panic_call(e, name),
                    _ => self.not_device(
                        self.expr_site(e),
                        &format!("the macro `{name}!`"),
                        "call a device function instead",
                    ),
                }
                KExpr::rejected()
            }
            Expression::Closure { .. } => {
                self.not_device(
                    self.expr_site(e),
                    "a closure",
                    "write a named device function and call it",
                );
                KExpr::rejected()
            }
            Expression::MethodCall { method, .. } => {
                self.not_device(
                    self.expr_site(e),
                    &format!("the method call `.{method}(..)`"),
                    "call a device function of this file, `f(x)`, instead",
                );
                KExpr::rejected()
            }
            _ => {
                self.not_device(self.expr_site(e), "this expression", "keep device code to arithmetic, comparisons, indexing, field access and calls to device functions");
                KExpr::rejected()
            }
        }
    }

    /// A name that is neither a local nor an enum variant: a module-level `const` of a scalar or fixed-array type
    /// is read by name; a `static`, a `const` of another type and an undeclared name are rejected.
    fn global(&mut self, e: &'ast Expression<'ast>, name: &str) -> KExpr {
        let site = self.expr_site(e);
        if let Some(t) = self.consts.get(name).cloned() {
            return match self.classify(&t, 0) {
                Ok(k) if is_plain_data(&k) => {
                    KExpr::new(KExprKind::Const(name.to_string()), Some(k))
                }
                Ok(_) => {
                    self.not_device(site, &format!("the module `const` `{name}` of type `{}`", show(&t)), "a `const` read by device code holds a scalar or a fixed-size array of scalars; pass anything else as a parameter");
                    KExpr::rejected()
                }
                Err(r) => {
                    self.reject_type(r, site);
                    KExpr::rejected()
                }
            };
        }
        if self.statics.contains(name) {
            self.not_device(site, &format!("the module `static` `{name}`"), "pass the value as a kernel parameter or in a `Buffer<T>`, or declare it `const` if it never changes");
        } else {
            self.not_device(
                site,
                &format!("the name `{name}`, which device code does not declare,"),
                "use a local, a parameter, a module-level `const` or a payload-free enum variant",
            );
        }
        KExpr::rejected()
    }

    fn literal(&mut self, e: &'ast Expression<'ast>, value: &Literal) -> KExpr {
        let ty = match value {
            Literal::IntSuffixed(_, suffix) => Scalar::named(suffix).map(KType::Scalar),
            Literal::Bool(_) => Some(KType::Scalar(Scalar::Bool)),
            Literal::Int(_) | Literal::Float(_) => None,
            Literal::String(_) => {
                self.reject_type(Reject::Str, self.expr_site(e));
                return KExpr::rejected();
            }
            Literal::Char(_) | Literal::Wide(_) => {
                self.not_device(
                    self.expr_site(e),
                    "this literal",
                    "use a suffixed integer or float literal",
                );
                return KExpr::rejected();
            }
        };
        KExpr::new(KExprKind::Lit(literal_text(value)), ty)
    }

    fn panic_call(&mut self, e: &'ast Expression<'ast>, name: &str) {
        self.report(
            PANIC,
            self.expr_site(e),
            format!("`{name}` can panic, which device code cannot do"),
            "panics on the device",
            "check the condition and return early, or write a status value to an output buffer for the host to read",
            "a lane cannot unwind, and one lane cannot stop the whole dispatch",
        );
    }

    fn call(
        &mut self,
        e: &'ast Expression<'ast>,
        function: &'ast Expression<'ast>,
        arguments: &'ast [(Option<String>, &'ast Expression<'ast>)],
    ) -> KExpr {
        let Expression::Identifier { name, .. } = function else {
            self.not_device(
                self.expr_site(e),
                "a call through an expression",
                "call a device function of this file by name",
            );
            return KExpr::rejected();
        };
        if let Some(decl) = self.fns.get(name).copied() {
            let site = self.expr_site(e);
            self.calls
                .entry(self.current.clone())
                .or_default()
                .push((name.clone(), site));
            let args = arguments.iter().map(|(_, a)| self.expr(a)).collect();
            let ty = decl.return_type.as_ref().and_then(|t| self.quiet_type(t));
            return KExpr::new(KExprKind::Call(Callee::Device, name.clone(), args), ty);
        }
        if let Some(b) = self.prelude.fns.get(name) {
            let ty = b.ret.as_ref().and_then(|t| self.quiet_type(t));
            let args = arguments.iter().map(|(_, a)| self.expr(a)).collect();
            return KExpr::new(KExprKind::Call(Callee::Builtin, name.clone(), args), ty);
        }
        match Intrinsic::from_call_name(name) {
            Some(i) if panics(i) => self.panic_call(e, name),
            _ if self.externs.contains(name) => self.not_device(self.expr_site(e), &format!("a call to the host function `{name}`"), "device code calls only device functions and kernel prelude builtins"),
            _ => self.not_device(
                self.expr_site(e),
                &format!("a call to `{name}`, which is not a device function,"),
                "call a function declared in this file, or a kernel prelude builtin such as `lane_id()` or `barrier(Scope::Group)`",
            ),
        }
        KExpr::rejected()
    }

    // ---------- recursion ----------

    /// Report every call that closes a cycle among the checked units, once.
    fn recursion(&mut self, units: &[KUnit]) {
        let mut state: BTreeMap<String, u8> = BTreeMap::new(); // 1 = on the path, 2 = done
        let mut found: Vec<(String, String, Site)> = Vec::new();
        for u in units {
            self.visit(&u.name, &mut state, &mut found);
        }
        for (caller, callee, site) in found {
            self.report(
                RECURSION,
                site,
                format!("`{caller}` calls `{callee}`, which is already on the call path: device code cannot recurse"),
                "this call closes a cycle",
                "rewrite the recursion as a counted `for` loop, using a fixed-size array as the stack if one is needed",
                "a kernel runs without a call stack, so every device call must be inlinable",
            );
        }
    }

    fn visit(
        &self,
        f: &str,
        state: &mut BTreeMap<String, u8>,
        found: &mut Vec<(String, String, Site)>,
    ) {
        if state.contains_key(f) {
            return;
        }
        state.insert(f.to_string(), 1);
        for (callee, site) in self.calls.get(f).into_iter().flatten() {
            match state.get(callee) {
                Some(1) => found.push((f.to_string(), callee.clone(), *site)),
                Some(_) => {}
                None => self.visit(callee, state, found),
            }
        }
        state.insert(f.to_string(), 2);
    }
}

/// A scalar, or a fixed-size array of plain data: what a module-level `const` read by device code may hold.
fn is_plain_data(k: &KType) -> bool {
    match k {
        KType::Scalar(_) => true,
        KType::Array(inner, _) => is_plain_data(inner),
        _ => false,
    }
}

/// The names a pattern binds.
fn bound_names(p: &Pattern<'_>, out: &mut Vec<String>) {
    match p {
        Pattern::Identifier(n) | Pattern::MutBinding(n) | Pattern::Ref(n) | Pattern::RefMut(n) => {
            out.push(n.clone())
        }
        Pattern::Tuple(ps) => ps.iter().for_each(|q| bound_names(q, out)),
        Pattern::Or(ps) => {
            if let Some(q) = ps.first() {
                bound_names(q, out);
            }
        }
        Pattern::Reference(q) => bound_names(q, out),
        Pattern::Wildcard
        | Pattern::EnumVariant(..)
        | Pattern::Literal(_)
        | Pattern::Range { .. } => {}
    }
}

/// Panics, decided by the intrinsic registry.
fn panics(i: Intrinsic) -> bool {
    i.diverges()
        || matches!(
            i,
            Intrinsic::Assert | Intrinsic::AssertEq | Intrinsic::AssertNe
        )
}

fn literal_text(l: &Literal) -> String {
    match l {
        Literal::Int(v) => v.to_string(),
        Literal::IntSuffixed(v, s) => format!("{v}{s}"),
        Literal::Wide(v) => v.to_string(),
        Literal::Float(f) => format!("{f:?}"),
        Literal::String(s) => format!("{s:?}"),
        Literal::Char(c) => format!("{c:?}"),
        Literal::Bool(b) => b.to_string(),
    }
}

fn binary_symbol(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Mod => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
        BinaryOp::BitAnd => "&",
        BinaryOp::BitOr => "|",
        BinaryOp::BitXor => "^",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
    }
}

fn compound_symbol(op: CompoundOp) -> &'static str {
    match op {
        CompoundOp::Add => "+",
        CompoundOp::Sub => "-",
        CompoundOp::Mul => "*",
        CompoundOp::Div => "/",
        CompoundOp::Mod => "%",
        CompoundOp::BitAnd => "&",
        CompoundOp::BitOr => "|",
        CompoundOp::BitXor => "^",
        CompoundOp::Shl => "<<",
        CompoundOp::Shr => ">>",
    }
}

/// A declared type as the author wrote it, for messages.
fn show(t: &Type) -> String {
    match t {
        Type::Int => "int".into(),
        Type::Int32 => "int32".into(),
        Type::Uint => "uint".into(),
        Type::Float => "float".into(),
        Type::Bool => "bool".into(),
        Type::String => "string".into(),
        Type::Custom(n) | Type::Generic(n) => n.clone(),
        Type::Parameterized(n, args) => format!(
            "{n}<{}>",
            args.iter().map(show).collect::<Vec<_>>().join(", ")
        ),
        Type::TraitObject(n) => format!("dyn {n}"),
        Type::ImplTrait(n) => format!("impl {n}"),
        Type::Option(i) => format!("Option<{}>", show(i)),
        Type::Result(a, b) => format!("Result<{}, {}>", show(a), show(b)),
        Type::Vec(i) => format!("Vec<{}>", show(i)),
        Type::Array(i, n) => format!("[{}; {n}]", show(i)),
        Type::Reference(i) | Type::MutableReference(i) => show(i),
        Type::Tuple(ts) => format!("({})", ts.iter().map(show).collect::<Vec<_>>().join(", ")),
        Type::FunctionPointer {
            params,
            return_type,
        } => {
            let ret = return_type
                .as_ref()
                .map(|r| format!(" -> {}", show(r)))
                .unwrap_or_default();
            format!(
                "fn({}){ret}",
                params.iter().map(show).collect::<Vec<_>>().join(", ")
            )
        }
        Type::ClosureTrait { kind, params, .. } => format!(
            "{kind}({})",
            params.iter().map(show).collect::<Vec<_>>().join(", ")
        ),
        other => format!("{other:?}"),
    }
}
