//! Read-only view of the Rust that the compiler emitted: function signatures, `let` widths,
//! call argument forms and variable uses. Used to report what the generated program
//! actually does so it can be compared with the IR decision. It decides nothing.

use super::emitted_types::{impl_type_name, type_parameters, EmittedType, FileTypes};
use quote::ToTokens;
use std::collections::{HashMap, HashSet};
use syn::visit::Visit;

/// Mode of a parameter as it appears in the emitted signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmittedMode {
    Owned,
    Ref,
    MutRef,
}

impl EmittedMode {
    pub fn label(self) -> &'static str {
        match self {
            EmittedMode::Owned => "owned",
            EmittedMode::Ref => "&",
            EmittedMode::MutRef => "&mut",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmittedParam {
    pub name: String,
    pub mode: EmittedMode,
    pub ty: EmittedType,
}

/// How an argument is written at a call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgForm {
    Borrow,
    BorrowMut,
    Clone,
    /// Text made of the value (`x.to_string()`).
    ToOwned,
    /// A bare variable (a move for non-Copy types, a copy for Copy types).
    Bare,
    Other,
}

impl ArgForm {
    pub fn label(self) -> &'static str {
        match self {
            ArgForm::Borrow => "borrow",
            ArgForm::BorrowMut => "borrow-mut",
            ArgForm::Clone => "clone",
            ArgForm::ToOwned => "to_string",
            ArgForm::Bare => "move",
            ArgForm::Other => "expr",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmittedArg {
    pub form: ArgForm,
    pub root: Option<String>,
    /// Position in the traversal order, to decide whether a later use exists.
    pub seq: usize,
    pub loop_depth: usize,
}

#[derive(Debug, Clone)]
pub struct EmittedCall {
    pub callee: String,
    /// True for `recv.method(..)`: the receiver is not among `args`.
    pub is_method: bool,
    pub args: Vec<EmittedArg>,
    /// A method call's receiver when it is a bare variable (`n.advance()`, not `n.clone().advance()`).
    pub receiver: Option<EmittedArg>,
    /// The type of that variable, when a declaration gives it.
    pub receiver_type: EmittedType,
}

#[derive(Debug, Clone)]
pub struct EmittedLet {
    pub name: String,
    pub width: Option<String>,
    pub mutable: bool,
    pub owned_init: bool,
    /// `let x = y` with `y` a bare variable, or `let x = if c { y } else { z }` (every branch tail that
    /// is a bare variable): a move of `y` unless its type is `Copy`.
    pub moved_from: Vec<Taken>,
    /// `let x = y.f` with `y` a bare variable: `(y.f, f)`, a partial move of `y`.
    pub field_from: Option<(Taken, String)>,
}

/// A variable whose value (or a field of it) a `let` takes.
#[derive(Debug, Clone)]
pub struct Taken {
    pub var: String,
    /// The type of what is taken, when a declaration gives it.
    pub ty: EmittedType,
    pub seq: usize,
    pub loop_depth: usize,
}

#[derive(Debug, Clone, Default)]
pub struct EmittedFn {
    pub name: String,
    pub params: Vec<EmittedParam>,
    pub lets: Vec<EmittedLet>,
    pub calls: Vec<EmittedCall>,
    /// `x.clone()` receivers by variable name.
    pub clones: HashMap<String, usize>,
    /// Whole reassignments `name = ..`: `(seq, name)`, at the position after the right side.
    pub assigns: Vec<(usize, String)>,
    /// Every use of a plain variable: `(seq, name, loop_depth)`.
    pub uses: Vec<(usize, String, usize)>,
    /// Names bound by a pattern (`let`, `for`, `match` arms, closure parameters): `(seq, name)`. A later use
    /// of the name may be the new binding.
    pub bindings: Vec<(usize, String)>,
    /// Loop depth of each binding in `bindings`, by its position.
    pub binding_depth: HashMap<usize, usize>,
    /// Positions of `return`, `break` and `continue` (a move right before leaving is not used again).
    pub exits: Vec<usize>,
    /// The branch path of every position that is a use or a move: `(branch node, arm)` pairs from the
    /// outermost `if`/`match` in. Two positions on different arms of one node never both run.
    pub paths: HashMap<usize, Vec<(usize, usize)>>,
    /// The `seq`s of those uses that are the base of a field access (`p` in `p.x`), not of the whole value.
    pub field_bases: std::collections::HashSet<usize>,
    /// Loop depth at which each variable was declared (parameters are 0).
    pub decl_depth: HashMap<String, usize>,
}

/// All functions of an emitted Rust file, keyed by `name` or `Type::name`.
#[derive(Debug, Clone)]
pub struct EmittedFile {
    pub fns: HashMap<String, EmittedFn>,
    /// What the file's type names mean.
    pub types: FileTypes,
}

/// Parse emitted Rust. Returns `None` if it is not valid Rust syntax.
pub fn parse_emitted(src: &str) -> Option<EmittedFile> {
    let file = syn::parse_file(src).ok()?;
    let types = FileTypes::of(&file);
    let mut fns = HashMap::new();
    for item in &file.items {
        match item {
            syn::Item::Fn(f) => {
                let name = f.sig.ident.to_string();
                fns.insert(
                    name.clone(),
                    analyze_fn(&name, &f.sig, &f.block, &types, Owner::default()),
                );
            }
            syn::Item::Impl(imp) => {
                let ty = impl_type_name(imp);
                let self_type = match types.resolve(&imp.self_ty, &HashSet::new()) {
                    // a type of another module: its methods in this file are still found by the name it is written under
                    EmittedType::Unknown => EmittedType::Declared(ty.clone()),
                    known => known,
                };
                let owner = Owner {
                    generics: type_parameters(&imp.generics),
                    self_type,
                };
                for it in &imp.items {
                    if let syn::ImplItem::Fn(m) = it {
                        let name = format!("{}::{}", ty, m.sig.ident);
                        fns.insert(
                            name.clone(),
                            analyze_fn(&name, &m.sig, &m.block, &types, owner.clone()),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    Some(EmittedFile { fns, types })
}

/// What the `impl` around a method declares.
#[derive(Debug, Clone, Default)]
struct Owner {
    generics: HashSet<String>,
    self_type: EmittedType,
}

fn mode_of_type(ty: &syn::Type) -> EmittedMode {
    match ty {
        syn::Type::Reference(r) if r.mutability.is_some() => EmittedMode::MutRef,
        syn::Type::Reference(_) => EmittedMode::Ref,
        _ => EmittedMode::Owned,
    }
}

fn analyze_fn(
    name: &str,
    sig: &syn::Signature,
    block: &syn::Block,
    types: &FileTypes,
    owner: Owner,
) -> EmittedFn {
    let mut generics = owner.generics;
    generics.extend(type_parameters(&sig.generics));
    let mut f = EmittedFn {
        name: name.to_string(),
        ..Default::default()
    };
    for input in &sig.inputs {
        match input {
            syn::FnArg::Receiver(r) => {
                let mode = match (&r.reference, r.mutability.is_some()) {
                    (Some(_), true) => EmittedMode::MutRef,
                    (Some(_), false) => EmittedMode::Ref,
                    (None, _) => EmittedMode::Owned,
                };
                f.params.push(EmittedParam {
                    name: "self".into(),
                    mode,
                    ty: owner.self_type.clone(),
                });
                f.decl_depth.insert("self".into(), 0);
            }
            syn::FnArg::Typed(t) => {
                let pname = pat_name(&t.pat).unwrap_or_default();
                f.decl_depth.insert(pname.clone(), 0);
                f.params.push(EmittedParam {
                    name: pname,
                    mode: mode_of_type(&t.ty),
                    ty: types.resolve(&t.ty, &generics),
                });
            }
        }
    }
    let scope = f
        .params
        .iter()
        .map(|p| (p.name.clone(), p.ty.clone()))
        .collect();
    let mut v = BodyVisitor {
        f: &mut f,
        types,
        generics,
        scope,
        seq: 0,
        loop_depth: 0,
        path: Vec::new(),
        nodes: 0,
    };
    v.visit_block(block);
    f
}

fn pat_name(p: &syn::Pat) -> Option<String> {
    match p {
        syn::Pat::Ident(i) => Some(i.ident.to_string()),
        syn::Pat::Type(t) => pat_name(&t.pat),
        syn::Pat::Reference(r) => pat_name(&r.pat),
        _ => None,
    }
}

/// The names a pattern binds.
#[derive(Default)]
struct PatternNames(Vec<String>);

impl<'ast> Visit<'ast> for PatternNames {
    fn visit_pat_ident(&mut self, p: &'ast syn::PatIdent) {
        self.0.push(p.ident.to_string());
        syn::visit::visit_pat_ident(self, p);
    }
}

struct BodyVisitor<'a> {
    f: &'a mut EmittedFn,
    types: &'a FileTypes,
    /// The type parameters of the function and its `impl`.
    generics: HashSet<String>,
    /// The variables in scope, innermost last, each with its type when a declaration gives it.
    scope: Vec<(String, EmittedType)>,
    seq: usize,
    loop_depth: usize,
    /// The current branch path (`EmittedFn::paths`) and the next branch node id.
    path: Vec<(usize, usize)>,
    nodes: usize,
}

/// The bare variables an expression's value can be: `y`, or the branch tails of an `if`/`match`/block
/// (`if c { y } else { z }`). Each is moved into the binding.
fn value_tail_vars(e: &syn::Expr, out: &mut Vec<String>) {
    match e {
        syn::Expr::Path(p) if p.path.segments.len() == 1 => out.push(p.path.segments[0].ident.to_string()),
        syn::Expr::Paren(p) => value_tail_vars(&p.expr, out),
        syn::Expr::Block(b) => block_tail_vars(&b.block, out),
        syn::Expr::If(i) => {
            block_tail_vars(&i.then_branch, out);
            if let Some((_, e)) = &i.else_branch {
                value_tail_vars(e, out);
            }
        }
        syn::Expr::Match(m) => m.arms.iter().for_each(|a| value_tail_vars(&a.body, out)),
        _ => {}
    }
}

fn block_tail_vars(b: &syn::Block, out: &mut Vec<String>) {
    if let Some(syn::Stmt::Expr(e, None)) = b.stmts.last() {
        value_tail_vars(e, out);
    }
}

fn root_ident(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Path(p) if p.path.segments.len() == 1 => Some(p.path.segments[0].ident.to_string()),
        syn::Expr::Field(f) => root_ident(&f.base),
        syn::Expr::Index(i) => root_ident(&i.expr),
        syn::Expr::Paren(p) => root_ident(&p.expr),
        syn::Expr::Reference(r) => root_ident(&r.expr),
        syn::Expr::MethodCall(m) => root_ident(&m.receiver),
        _ => None,
    }
}

impl<'a> BodyVisitor<'a> {
    fn type_of_var(&self, var: &str) -> EmittedType {
        self.scope
            .iter()
            .rev()
            .find(|(n, _)| n == var)
            .map(|(_, t)| t.clone())
            .unwrap_or_default()
    }

    fn type_of(&self, e: &syn::Expr) -> EmittedType {
        self.types
            .of_expr(e, &self.generics, &|v| self.type_of_var(v))
    }

    /// Visit something whose bindings end with it.
    fn scoped(&mut self, visit: impl FnOnce(&mut Self)) {
        let outer = self.scope.len();
        visit(self);
        self.scope.truncate(outer);
    }

    fn classify_arg(&self, e: &syn::Expr) -> (ArgForm, Option<String>) {
        match e {
            syn::Expr::Reference(r) => {
                let form = if r.mutability.is_some() {
                    ArgForm::BorrowMut
                } else {
                    ArgForm::Borrow
                };
                (form, root_ident(&r.expr))
            }
            syn::Expr::MethodCall(m) if m.method == "clone" && m.args.is_empty() => {
                (ArgForm::Clone, root_ident(&m.receiver))
            }
            syn::Expr::MethodCall(m)
                if m.args.is_empty()
                    && self
                        .types
                        .makes_text(&self.type_of(&m.receiver), &m.method.to_string()) =>
            {
                (ArgForm::ToOwned, root_ident(&m.receiver))
            }
            syn::Expr::Path(p) if p.path.segments.len() == 1 => {
                (ArgForm::Bare, Some(p.path.segments[0].ident.to_string()))
            }
            syn::Expr::Paren(p) => self.classify_arg(&p.expr),
            other => (ArgForm::Other, root_ident(other)),
        }
    }

    fn width_of_init(init: &syn::Expr) -> Option<String> {
        match init {
            syn::Expr::Lit(l) => match &l.lit {
                syn::Lit::Int(i) if !i.suffix().is_empty() => Some(i.suffix().to_string()),
                syn::Lit::Float(f) if !f.suffix().is_empty() => Some(f.suffix().to_string()),
                _ => None,
            },
            syn::Expr::Cast(c) => Some(c.ty.to_token_stream().to_string()),
            syn::Expr::Unary(u) => Self::width_of_init(&u.expr),
            syn::Expr::Paren(p) => Self::width_of_init(&p.expr),
            _ => None,
        }
    }

    /// Classify and visit the arguments of a call. `seq` of each argument is the traversal
    /// position *after* its own uses, so only uses with a larger `seq` are "later" uses.
    fn record_call(
        &mut self,
        callee: String,
        is_method: bool,
        args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
    ) {
        self.record_call_on(callee, is_method, args, None, EmittedType::Unknown);
    }

    fn record_call_on(
        &mut self,
        callee: String,
        is_method: bool,
        args: &syn::punctuated::Punctuated<syn::Expr, syn::Token![,]>,
        receiver: Option<EmittedArg>,
        receiver_type: EmittedType,
    ) {
        let mut eargs = Vec::new();
        for a in args {
            let (form, root) = self.classify_arg(a);
            self.visit_expr(a);
            eargs.push(EmittedArg {
                form,
                root,
                seq: self.seq,
                loop_depth: self.loop_depth,
            });
        }
        self.f.calls.push(EmittedCall {
            callee,
            is_method,
            args: eargs,
            receiver,
            receiver_type,
        });
    }
}

impl<'ast, 'a> Visit<'ast> for BodyVisitor<'a> {
    fn visit_local(&mut self, l: &'ast syn::Local) {
        // Visit the initializer first: uses inside it precede the new binding.
        if let Some(init) = &l.init {
            self.visit_expr(&init.expr);
        }
        if let Some(name) = pat_name(&l.pat) {
            let mutable = matches!(&l.pat, syn::Pat::Ident(i) if i.mutability.is_some());
            let mut width = match &l.pat {
                syn::Pat::Type(t) => Some(t.ty.to_token_stream().to_string()),
                _ => None,
            };
            if width.is_none() {
                width = l.init.as_ref().and_then(|i| Self::width_of_init(&i.expr));
            }
            let owned_init = l
                .init
                .as_ref()
                .is_some_and(|i| !matches!(&*i.expr, syn::Expr::Reference(_)));
            let ty = match &l.pat {
                syn::Pat::Type(t) => self.types.resolve(&t.ty, &self.generics),
                _ => l
                    .init
                    .as_ref()
                    .map(|i| self.type_of(&i.expr))
                    .unwrap_or_default(),
            };
            let (seq, loop_depth) = (self.seq, self.loop_depth);
            let mut tails = Vec::new();
            if let Some(i) = &l.init {
                value_tail_vars(&i.expr, &mut tails);
            }
            let moved_from = tails
                .into_iter()
                .map(|var| Taken {
                    ty: self.type_of_var(&var),
                    var,
                    seq,
                    loop_depth,
                })
                .collect();
            let field_from = match l.init.as_ref().map(|i| &*i.expr) {
                Some(e @ syn::Expr::Field(f)) => match (&*f.base, &f.member) {
                    (syn::Expr::Path(p), syn::Member::Named(m)) if p.path.segments.len() == 1 => {
                        let var = p.path.segments[0].ident.to_string();
                        Some((
                            Taken {
                                var,
                                ty: self.type_of(e),
                                seq,
                                loop_depth,
                            },
                            m.to_string(),
                        ))
                    }
                    _ => None,
                },
                _ => None,
            };
            self.f.decl_depth.insert(name.clone(), self.loop_depth);
            self.seq += 1;
            self.f.bindings.push((self.seq, name.clone()));
            self.f.binding_depth.insert(self.seq, self.loop_depth);
            self.scope.push((name.clone(), ty));
            self.f.lets.push(EmittedLet {
                name,
                width,
                mutable,
                owned_init,
                moved_from,
                field_from,
            });
        } else {
            // a pattern that takes the value apart: its names hide the outer ones
            let mut names = PatternNames::default();
            names.visit_pat(&l.pat);
            self.scope
                .extend(names.0.into_iter().map(|n| (n, EmittedType::Unknown)));
        }
    }

    fn visit_block(&mut self, b: &'ast syn::Block) {
        self.scoped(|v| syn::visit::visit_block(v, b));
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            let callee = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::");
            self.record_call(callee, false, &c.args);
        } else {
            self.visit_expr(&c.func);
            for a in &c.args {
                self.visit_expr(a);
            }
        }
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        if m.method == "clone" && m.args.is_empty() {
            if let Some(r) = root_ident(&m.receiver) {
                *self.f.clones.entry(r).or_insert(0) += 1;
            }
        }
        self.visit_expr(&m.receiver);
        let receiver = match &*m.receiver {
            syn::Expr::Path(p) if p.path.segments.len() == 1 => Some(EmittedArg {
                form: ArgForm::Bare,
                root: Some(p.path.segments[0].ident.to_string()),
                seq: self.seq,
                loop_depth: self.loop_depth,
            }),
            _ => None,
        };
        let receiver_type = receiver
            .as_ref()
            .and_then(|r| r.root.as_deref())
            .map(|v| self.type_of_var(v))
            .unwrap_or_default();
        self.record_call_on(m.method.to_string(), true, &m.args, receiver, receiver_type);
    }

    fn visit_expr_assign(&mut self, a: &'ast syn::ExprAssign) {
        // the right side runs first; the target is (re)initialized, not read
        self.visit_expr(&a.right);
        match &*a.left {
            syn::Expr::Path(p) if p.path.segments.len() == 1 => {
                self.seq += 1;
                self.f.assigns.push((self.seq, p.path.segments[0].ident.to_string()));
            }
            left => self.visit_expr(left),
        }
    }

    fn visit_pat_ident(&mut self, p: &'ast syn::PatIdent) {
        self.seq += 1;
        self.f.bindings.push((self.seq, p.ident.to_string()));
        self.f.binding_depth.insert(self.seq, self.loop_depth);
        self.scope.push((p.ident.to_string(), EmittedType::Unknown));
        syn::visit::visit_pat_ident(self, p);
    }

    fn visit_expr_return(&mut self, r: &'ast syn::ExprReturn) {
        syn::visit::visit_expr_return(self, r);
        self.f.exits.push(self.seq);
    }

    fn visit_expr_break(&mut self, b: &'ast syn::ExprBreak) {
        syn::visit::visit_expr_break(self, b);
        self.f.exits.push(self.seq);
    }

    fn visit_expr_closure(&mut self, c: &'ast syn::ExprClosure) {
        // a closure body runs when the closure is called, not once per iteration of the loop around it
        let depth = std::mem::replace(&mut self.loop_depth, 0);
        self.scoped(|v| syn::visit::visit_expr_closure(v, c));
        self.loop_depth = depth;
    }

    fn visit_expr_continue(&mut self, c: &'ast syn::ExprContinue) {
        syn::visit::visit_expr_continue(self, c);
        self.f.exits.push(self.seq);
    }

    fn visit_expr_if(&mut self, i: &'ast syn::ExprIf) {
        // the bindings of an `if let` end with its first branch
        let outer = self.scope.len();
        self.visit_expr(&i.cond);
        let node = self.nodes;
        self.nodes += 1;
        self.path.push((node, 0));
        self.visit_block(&i.then_branch);
        self.scope.truncate(outer);
        if let Some((_, e)) = &i.else_branch {
            *self.path.last_mut().expect("pushed") = (node, 1);
            self.visit_expr(e);
        }
        self.path.pop();
    }

    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        self.visit_expr(&m.expr);
        let node = self.nodes;
        self.nodes += 1;
        for (k, arm) in m.arms.iter().enumerate() {
            self.path.push((node, k));
            self.scoped(|v| v.visit_arm(arm));
            self.path.pop();
        }
    }

    fn visit_expr_field(&mut self, f: &'ast syn::ExprField) {
        self.visit_expr(&f.base);
        if matches!(&*f.base, syn::Expr::Path(p) if p.path.segments.len() == 1) {
            self.f.field_bases.insert(self.seq);
        }
    }

    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        if p.path.segments.len() == 1 {
            self.seq += 1;
            self.f.paths.insert(self.seq, self.path.clone());
            self.f
                .uses
                .push((self.seq, p.path.segments[0].ident.to_string(), self.loop_depth));
        }
    }

    fn visit_expr_for_loop(&mut self, f: &'ast syn::ExprForLoop) {
        self.visit_expr(&f.expr);
        self.loop_depth += 1;
        if let Some(n) = pat_name(&f.pat) {
            self.f.decl_depth.insert(n, self.loop_depth);
        }
        // over an array written out, the variable has the elements' type
        let element = match &*f.expr {
            syn::Expr::Array(a) => a.elems.first().map(|e| self.type_of(e)),
            _ => None,
        };
        self.scoped(|v| {
            v.visit_pat(&f.pat);
            if let (syn::Pat::Ident(p), Some(t)) = (&*f.pat, element) {
                v.scope.push((p.ident.to_string(), t));
            }
            v.visit_block(&f.body);
        });
        self.loop_depth -= 1;
    }

    fn visit_expr_while(&mut self, w: &'ast syn::ExprWhile) {
        self.loop_depth += 1;
        self.scoped(|v| {
            v.visit_expr(&w.cond);
            v.visit_block(&w.body);
        });
        self.loop_depth -= 1;
    }

    fn visit_expr_loop(&mut self, l: &'ast syn::ExprLoop) {
        self.loop_depth += 1;
        self.visit_block(&l.body);
        self.loop_depth -= 1;
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        use syn::parse::Parser;
        let parser = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = parser.parse2(m.tokens.clone()) {
            for a in &args {
                self.visit_expr(a);
            }
        }
    }
}

impl EmittedFn {
    /// True when `var` is used again after traversal position `seq`, or the position is inside
    /// a loop that does not contain the variable's declaration (so the next iteration reuses it).
    pub fn used_after(&self, var: &str, seq: usize, loop_depth: usize) -> bool {
        if self.uses.iter().any(|(s, n, _)| n == var && *s > seq) {
            return true;
        }
        let decl = self.decl_depth.get(var).copied().unwrap_or(0);
        loop_depth > decl
    }
}
