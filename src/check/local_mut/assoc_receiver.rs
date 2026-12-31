//! WJ0225: a trait method declared without `self` is an associated function, and a body that needs a receiver
//! cannot implement it.
//!
//! A trait method that writes no `self` parameter is static, as in Rust (ADR-0051): `Widget::label()` and
//! `T::label()` call it, and no value is passed. An implementation of that method (or the trait's own default body)
//! that uses `self`, a field of the implementing type by its bare name, or declares a `self` parameter itself, has a
//! receiver the trait does not. The compiled build rejects it (rustc E0185 / E0424), so the check reports it first,
//! with the remedy: write `self` on the trait's method.
//!
//! Decided from declarations only: whether the trait's source declaration has a `self` parameter, and whether the
//! body mentions `self` or a declared field of its type that no local binding of the function shadows.

use super::facts::Facts;
use crate::check::front::Parsed;
use crate::check::semantic::visit::{walk_block, Visitor};
use crate::diagnostics::{Diagnostic, SourceIndex};
use crate::parser::ast::core::{EnumPatternBinding, Expression, ImplBlock, Item, Parameter, Pattern, Statement, TraitDecl};
use crate::parser::SourceLocation;
use crate::type_classification::type_name_leaf;
use std::collections::{HashMap, HashSet};

/// The registry code.
pub const CODE: &str = "WJ0225";

/// What a body asks of a receiver: the first mention of `self`, else the first bare use of a declared field.
struct Uses<'a> {
    fields: &'a HashSet<String>,
    bound: HashSet<String>,
    self_at: Option<SourceLocation>,
    field_at: Vec<(String, SourceLocation)>,
    /// Identifiers written as the callee of a call (`count()`): a function, never a field.
    callees: HashSet<*const Expression<'static>>,
}

impl Visitor for Uses<'_> {
    fn expr(&mut self, e: &Expression<'_>) {
        if let Expression::Call { function, .. } = e {
            self.callees.insert(*function as *const Expression<'_> as *const Expression<'static>);
        }
        if self.callees.contains(&(e as *const Expression<'_> as *const Expression<'static>)) {
            return;
        }
        if let Expression::Identifier { name, location } = e {
            if name == "self" {
                self.self_at.get_or_insert_with(|| location.clone());
            } else if self.fields.contains(name) {
                self.field_at.push((name.clone(), location.clone()));
            }
        }
    }
    fn pattern(&mut self, p: &Pattern<'_>) {
        match p {
            Pattern::Identifier(n) | Pattern::Ref(n) | Pattern::RefMut(n) | Pattern::MutBinding(n) => {
                self.bound.insert(n.clone());
            }
            Pattern::EnumVariant(_, EnumPatternBinding::Single(n)) => {
                self.bound.insert(n.clone());
            }
            Pattern::EnumVariant(_, EnumPatternBinding::Struct(fs, _)) => {
                self.bound.extend(fs.iter().map(|(n, _)| n.clone()));
            }
            _ => {}
        }
    }
    fn closure(&mut self, params: &[String]) {
        self.bound.extend(params.iter().cloned());
    }
}

/// A use of a receiver in `f`: the word to point at and its location.
fn receiver_use(params: &[Parameter<'_>], body: &[&Statement<'_>], fields: &HashSet<String>) -> Option<(String, SourceLocation)> {
    let mut u = Uses { fields, bound: params.iter().map(|p| p.name.clone()).collect(), self_at: None, field_at: Vec::new(), callees: HashSet::new() };
    walk_block(&mut u, body);
    if let Some(at) = u.self_at {
        return Some(("self".to_string(), at));
    }
    let bound = u.bound;
    u.field_at.into_iter().find(|(n, _)| !bound.contains(n))
}

fn declares_self(params: &[Parameter<'_>]) -> bool {
    params.iter().any(|p| p.name == "self")
}

fn traits<'p, 'a>(items: &'p [Item<'a>], out: &mut HashMap<String, Vec<&'p TraitDecl<'a>>>) {
    for item in items {
        match item {
            Item::Trait { decl, .. } => out.entry(type_name_leaf(&decl.name).to_string()).or_default().push(decl),
            Item::Mod { items, .. } => traits(items, out),
            _ => {}
        }
    }
}

fn struct_fields(items: &[Item<'_>], out: &mut HashMap<String, HashSet<String>>) {
    for item in items {
        match item {
            Item::Struct { decl, .. } => {
                out.entry(type_name_leaf(&decl.name).to_string()).or_default().extend(decl.fields.iter().map(|f| f.name.clone()));
            }
            Item::Mod { items, .. } => struct_fields(items, out),
            _ => {}
        }
    }
}

fn trait_impls<'p>(items: &'p [Item<'static>], out: &mut Vec<&'p ImplBlock<'static>>) {
    for item in items {
        match item {
            Item::Impl { block, .. } if block.trait_name.is_some() => out.push(block),
            Item::Mod { items, .. } => trait_impls(items, out),
            _ => {}
        }
    }
}

/// Every declaration of trait `leaf` has `method` and writes no `self` on it.
fn static_by_declaration(homes: &[&TraitDecl<'_>], method: &str) -> bool {
    homes.iter().all(|t| t.methods.iter().find(|m| m.name == method).is_some_and(|m| !declares_self(&m.parameters)))
}

fn report(p: &Parsed, what: String, used: Option<(String, SourceLocation)>, declared: Option<(usize, usize)>, trait_leaf: &str, method: &str, out: &mut Vec<Diagnostic>) {
    let ix = SourceIndex::new(p.file.clone(), &p.text);
    let mut d = Diagnostic::error(CODE, what);
    if let Some((word, loc)) = used {
        if let Some(sp) = crate::check::locate::Locator::new(&ix).word(&loc, &word) {
            d = d.at(sp.with_label(format!("`{word}` needs a receiver here")));
        }
    } else if let Some((start, end)) = declared {
        d = d.at(ix.span(start, end).with_label("this implementation declares a receiver the trait does not"));
    }
    out.push(
        d.with_help(format!("write `self` on `{method}` in trait `{trait_leaf}` (`fn {method}(self, ..)`, `&self` or `&mut self`) when it is an instance method; leave it without `self` and without any use of `self` when it is an associated function"))
            .with_note(format!("a trait method with no `self` parameter is an associated function (ADR-0051): `{trait_leaf}::{method}` is called as `Type::{method}(..)` or `T::{method}(..)`, never on a value")),
    );
}

/// `WJ0225` diagnostics for every file of one program.
pub fn run(parsed: &[&Parsed], facts: &Facts, out: &mut Vec<Diagnostic>) {
    let mut table: HashMap<String, Vec<&TraitDecl<'_>>> = HashMap::new();
    let mut fields: HashMap<String, HashSet<String>> = HashMap::new();
    for p in parsed {
        traits(&p.program.items, &mut table);
        struct_fields(&p.program.items, &mut fields);
    }
    let none = HashSet::new();
    for p in parsed.iter().filter(|p| !facts.unanalyzed.contains(&p.file)) {
        let mut blocks = Vec::new();
        trait_impls(&p.program.items, &mut blocks);
        for block in blocks {
            let trait_name = block.trait_name.as_deref().unwrap_or_default();
            let leaf = type_name_leaf(trait_name);
            let Some(homes) = table.get(leaf) else { continue };
            let owner = type_name_leaf(&block.type_name);
            let own_fields = fields.get(owner).unwrap_or(&none);
            for f in &block.functions {
                if !static_by_declaration(homes, &f.name) {
                    continue;
                }
                let used = receiver_use(&f.parameters, &f.body, own_fields);
                if !declares_self(&f.parameters) && used.is_none() {
                    continue;
                }
                let declared = p.parser.span_snapshot().param(&f.parameters, 0).filter(|_| declares_self(&f.parameters)).map(|sp| (sp.byte_start, sp.byte_end));
                report(p, format!("`{owner}::{}` needs a receiver, but trait `{leaf}` declares `{}` without `self`", f.name, f.name), used, declared, leaf, &f.name, out);
            }
        }
        // the trait's own default bodies
        let mut own: HashMap<String, Vec<&TraitDecl<'_>>> = HashMap::new();
        traits(&p.program.items, &mut own);
        for (leaf, decls) in &own {
            for t in decls {
                for m in t.methods.iter().filter(|m| !declares_self(&m.parameters)) {
                    let Some(body) = &m.body else { continue };
                    if let Some(u) = receiver_use(&m.parameters, body, &none) {
                        report(p, format!("default body of `{leaf}::{}` uses `self`, but the method is declared without `self`", m.name), Some(u), None, leaf, &m.name, out);
                    }
                }
            }
        }
    }
}
