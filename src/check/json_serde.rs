//! `WJ0224`: typed JSON (`json.to_string(v)`, `json.to_string_pretty(v)`, `json.parse_string::<T>(s)`) applied to a
//! type that cannot be encoded: a declared function, closure or trait-object type, or a project struct or enum
//! holding one, directly or through any chain of project types. The compiled build derives serde exactly for the
//! types every field of which is encodable (`codegen/rust/trait_derivation.rs`) and would otherwise stop in rustc
//! (`Serialize` is not implemented); the interpreter would encode the value anyway. This check gives both engines
//! one verdict, before either runs.
//!
//! Capability is computed from declarations only, as a fixed point over every struct and enum of every module: a
//! type is incapable when one of its members is, so cycles and mutually recursive types are handled. A name declared
//! more than once, a std or foreign type (a path starting outside the project, or a name the file imports from one)
//! and a generic parameter are never judged. The value's type is known only from a declaration (a parameter or `let`
//! annotation, a struct literal, a turbofish), never from a name.

use super::front::Parsed;
use super::locate::Locator;
use super::match_variants::Binds;
use super::semantic::{walk_block, Visitor};
use crate::diagnostics::{Diagnostic, SourceIndex};
use crate::parser::ast::core::{Expression, FunctionDecl, Item, Parameter, Pattern, Statement};
use crate::parser::ast::operators::UnaryOp;
use crate::parser::ast::types::SourceLocation;
use crate::parser::{EnumVariantData, Type};
use std::collections::{HashMap, HashSet};

pub const CODE: &str = "WJ0224";

/// Each declared name with the members of every declaration of it: `(member label, member type)`.
type Decls = HashMap<String, Vec<Vec<(String, Type)>>>;

fn collect(items: &[Item<'_>], out: &mut Decls) {
    for item in items {
        match item {
            Item::Struct { decl, .. } => {
                let mut members: Vec<(String, Type)> = decl
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.field_type.clone()))
                    .collect();
                for (i, t) in decl.tuple_fields.iter().flatten().enumerate() {
                    members.push((i.to_string(), t.clone()));
                }
                out.entry(decl.name.clone()).or_default().push(members);
            }
            Item::Enum { decl, .. } => {
                let mut members = Vec::new();
                for v in &decl.variants {
                    match &v.data {
                        EnumVariantData::Unit => {}
                        EnumVariantData::Tuple(ts) => {
                            members.extend(ts.iter().map(|t| (v.name.clone(), t.clone())))
                        }
                        EnumVariantData::Struct(fs) => {
                            members.extend(fs.iter().map(|(_, t)| (v.name.clone(), t.clone())))
                        }
                    }
                }
                out.entry(decl.name.clone()).or_default().push(members);
            }
            Item::Mod { items, .. } => collect(items, out),
            _ => {}
        }
    }
}

/// What a type name written in one file can mean: the project types known to be incapable (`bad`: name -> reason),
/// the project's top-level modules, and the names the file imports from outside the project.
struct Scope<'a> {
    bad: &'a HashMap<String, String>,
    project_roots: &'a HashSet<String>,
    imported_from_outside: HashSet<String>,
}

impl Scope<'_> {
    /// True when the first segment of a `use` path or a qualified type names something outside the project (std, a
    /// dependency): a type reached through it is never one of the project's declarations.
    fn outside(&self, first: &str) -> bool {
        !matches!(first, "crate" | "self" | "super") && !self.project_roots.contains(first)
    }

    /// The incapable project type `name` (bare or qualified) means in this file, with the reason.
    fn incapable(&self, name: &str) -> Option<(String, String)> {
        let leaf = crate::type_classification::type_name_leaf(name);
        let first = name.split("::").next().unwrap_or(name);
        if (first != name && self.outside(first))
            || (first == name && self.imported_from_outside.contains(name))
        {
            return None;
        }
        self.bad
            .get(leaf)
            .map(|why| (leaf.to_string(), why.clone()))
    }
}

/// Why `t` cannot be encoded, read in `scope`.
fn blocked(t: &Type, scope: &Scope<'_>) -> Option<(String, String)> {
    let named = |n: &str| scope.incapable(n);
    match t {
        _ if crate::type_classification::json_unencodable(t)
            == Some(crate::type_classification::JsonUnencodable::Callable) =>
        {
            Some((
                "this type".to_string(),
                "a function or trait-object type".to_string(),
            ))
        }
        _ if crate::type_classification::json_unencodable(t).is_some() => {
            Some(("this type".to_string(), "a raw pointer".to_string()))
        }
        Type::Vec(inner)
        | Type::Option(inner)
        | Type::Reference(inner)
        | Type::MutableReference(inner)
        | Type::Array(inner, _) => blocked(inner, scope),
        Type::Result(a, b) => blocked(a, scope).or_else(|| blocked(b, scope)),
        Type::Tuple(items) => items.iter().find_map(|i| blocked(i, scope)),
        Type::Parameterized(base, args) => {
            named(base).or_else(|| args.iter().find_map(|a| blocked(a, scope)))
        }
        Type::Custom(n) => named(n),
        _ => None,
    }
}

/// The least fixed point of "has an incapable member" over the declarations: name -> why the type is not encodable.
fn incapable(decls: &Decls, project_roots: &HashSet<String>) -> HashMap<String, String> {
    let mut bad: HashMap<String, String> = HashMap::new();
    loop {
        let mut grew = false;
        for (name, defs) in decls {
            let [members] = defs.as_slice() else { continue };
            if bad.contains_key(name) {
                continue;
            }
            let found = members.iter().find_map(|(label, t)| {
                let scope = Scope {
                    bad: &bad,
                    project_roots,
                    imported_from_outside: HashSet::new(),
                };
                blocked(t, &scope).map(|(via, why)| {
                    if via == "this type" {
                        format!("its member `{label}` has {why}, which JSON cannot represent")
                    } else {
                        format!(
                            "its member `{label}` holds `{via}`, which cannot be encoded ({why})"
                        )
                    }
                })
            });
            if let Some(why) = found {
                bad.insert(name.clone(), why);
                grew = true;
            }
        }
        if !grew {
            return bad;
        }
    }
}

pub fn run(parsed: &[&Parsed], out: &mut Vec<Diagnostic>) {
    let mut decls = Decls::new();
    for p in parsed {
        collect(&p.program.items, &mut decls);
    }
    let project_roots: HashSet<String> = parsed.iter().flat_map(|p| project_roots_of(p)).collect();
    let bad = incapable(&decls, &project_roots);
    if bad.is_empty() {
        return;
    }
    for p in parsed {
        if !imports_json(&p.program.items) {
            continue;
        }
        let six = SourceIndex::new(p.file.clone(), &p.text);
        let mut w = Uses {
            scope: Scope {
                bad: &bad,
                project_roots: &project_roots,
                imported_from_outside: HashSet::new(),
            },
            loc: Locator::new(&six),
            known: HashMap::new(),
            bound: HashMap::new(),
            out: &mut *out,
        };
        let scope = &mut w.scope;
        imports_from_outside(&p.program.items, scope);
        w.items(&p.program.items);
    }
}

fn imports_json(items: &[Item<'_>]) -> bool {
    crate::module_system::type_declarations::imports_std_json(items)
}

/// The names a file's modules can reach by their first segment: the file's own module (its stem, or its folder for
/// a `mod.wj`) and the modules it declares inline.
fn project_roots_of(p: &Parsed) -> Vec<String> {
    let path = std::path::Path::new(&p.file);
    let own = match path.file_stem().and_then(|s| s.to_str()) {
        Some("mod") => path
            .parent()
            .and_then(|d| d.file_name())
            .and_then(|s| s.to_str()),
        stem => stem,
    };
    let inline = p.program.items.iter().filter_map(|i| match i {
        Item::Mod { name, .. } => Some(name.as_str()),
        _ => None,
    });
    own.into_iter().chain(inline).map(str::to_string).collect()
}

/// Records the names `items` bind by a `use` of a path outside the project (`use other::Handler` binds `Handler`):
/// a value of such a type is never a project type of the same name.
fn imports_from_outside(items: &[Item<'_>], scope: &mut Scope<'_>) {
    for item in items {
        match item {
            Item::Use { path, alias, .. } => {
                if let (Some(first), Some(last)) = (path.first(), path.last()) {
                    if scope.outside(first) && last != "*" {
                        let bound = alias.clone().unwrap_or_else(|| last.clone());
                        scope.imported_from_outside.insert(bound);
                    }
                }
            }
            Item::Mod { items, .. } => imports_from_outside(items, scope),
            _ => {}
        }
    }
}

struct Uses<'a, 'o> {
    scope: Scope<'a>,
    loc: Locator<'a>,
    known: HashMap<String, Type>,
    bound: HashMap<String, usize>,
    out: &'o mut Vec<Diagnostic>,
}

/// `json.f(..)` or `json::f(..)`: the function name when the receiver is the std module (not a local named `json`).
type JsonCall<'e, 'a> = (
    &'e str,
    &'e [(Option<String>, &'a Expression<'a>)],
    Option<&'e Vec<Type>>,
);

fn json_call<'e, 'a>(
    e: &'e Expression<'a>,
    bound: &HashMap<String, usize>,
) -> Option<JsonCall<'e, 'a>> {
    match e {
        Expression::MethodCall {
            object: Expression::Identifier { name, .. },
            method,
            type_args,
            arguments,
            ..
        } if name == "json" && !bound.contains_key("json") => {
            Some((method.as_str(), arguments.as_slice(), type_args.as_ref()))
        }
        Expression::Call {
            function: Expression::Identifier { name, .. },
            arguments,
            ..
        } => {
            let (head, func) = name.rsplit_once("::")?;
            (head == "json" || head == "std::json").then_some((func, arguments.as_slice(), None))
        }
        _ => None,
    }
}

impl Uses<'_, '_> {
    fn items(&mut self, items: &[Item<'_>]) {
        for item in items {
            match item {
                Item::Function { decl, .. } => self.function(decl),
                Item::Impl { block, .. } => block.functions.iter().for_each(|f| self.function(f)),
                Item::Mod { items, .. } => self.items(items),
                _ => {}
            }
        }
    }

    fn function(&mut self, f: &FunctionDecl<'_>) {
        self.scope(&f.parameters, &f.body);
    }

    fn scope(&mut self, parameters: &[Parameter<'_>], body: &[&Statement<'_>]) {
        self.bound.clear();
        self.known.clear();
        for p in parameters {
            *self.bound.entry(p.name.clone()).or_default() += 1;
        }
        walk_block(&mut Binds(&mut self.bound), body);
        for p in parameters {
            if self.bound.get(&p.name) == Some(&1) {
                self.known.insert(p.name.clone(), p.type_.clone());
            }
        }
        walk_block(self, body);
    }

    fn type_of(&self, e: &Expression<'_>) -> Option<Type> {
        match e {
            Expression::Identifier { name, .. } => self.known.get(name).cloned(),
            Expression::StructLiteral { name, .. } => Some(Type::Custom(name.clone())),
            Expression::Unary {
                op: UnaryOp::Ref | UnaryOp::MutRef,
                operand,
                ..
            } => self.type_of(operand),
            _ => None,
        }
    }

    fn report(&mut self, t: &Type, word: &str, loc: &SourceLocation) {
        let Some((name, why)) = blocked(t, &self.scope) else {
            return;
        };
        let shown = if name == "this type" {
            "the value".to_string()
        } else {
            format!("`{name}`")
        };
        let why = if name == "this type" {
            format!("it holds {why}, which JSON cannot represent")
        } else {
            why
        };
        let mut d = Diagnostic::error(CODE, format!("{shown} cannot be converted to JSON: {why}"));
        if let Some(sp) = self.loc.word(loc, word) {
            d = d.at(sp.with_label(format!("`json.{word}` needs every field to be encodable")));
        }
        d = d.with_help("give the type only fields JSON can hold (numbers, `string`, `bool`, `Option`, lists, maps and project types made of them), or convert it to such a type before calling `json`; for a value that is not a fixed shape use `json.Value`".to_string());
        self.out.push(d);
    }

    /// The type a `parse_string` call is declared to produce: its turbofish, or the `let` annotation around it.
    fn parse_target(&self, value: &Expression<'_>, declared: &Option<Type>) -> Option<Type> {
        let is_parse = |e: &Expression<'_>| {
            json_call(e, &self.bound).is_some_and(|(f, _, _)| f == "parse_string")
        };
        if let Expression::TryOp { expr, .. } = value {
            return is_parse(expr).then(|| declared.clone()).flatten();
        }
        if is_parse(value) {
            return match declared {
                Some(Type::Result(ok, _)) => Some((**ok).clone()),
                _ => None,
            };
        }
        None
    }
}

impl Visitor for Uses<'_, '_> {
    fn stmt(&mut self, s: &Statement<'_>) {
        if let Statement::Let {
            pattern,
            type_,
            value,
            location,
            ..
        } = s
        {
            if let Some(t) = self.parse_target(value, type_) {
                self.report(&t, "parse_string", location);
            }
            if let Pattern::Identifier(n) | Pattern::MutBinding(n) = pattern {
                if self.bound.get(n) == Some(&1) {
                    let t = match type_ {
                        Some(t) => Some(t.clone()),
                        None => self.type_of(value),
                    };
                    if let Some(t) = t {
                        self.known.insert(n.clone(), t);
                    }
                }
            }
        }
    }

    fn expr(&mut self, e: &Expression<'_>) {
        let Some((func, args, targs)) = json_call(e, &self.bound) else {
            return;
        };
        let loc = e.location();
        match func {
            "to_string" | "to_string_pretty" => {
                if let Some(t) = args.first().and_then(|(_, a)| self.type_of(a)) {
                    self.report(&t, func, &loc);
                }
            }
            "parse_string" => {
                if let Some(t) = targs.and_then(|t| t.first()) {
                    self.report(t, func, &loc);
                }
            }
            _ => {}
        }
    }
}
