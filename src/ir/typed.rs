//! The typed IR, part 1 (one front end): every expression of a module with its static type and, for a read of a
//! place, whether it shares, changes, moves or copies the value. One check refuses from it (a closure that gives
//! another type than its place declares, `check::closure_results`); nothing compiles from it.
//! The types come from `typing::expr_types`; this module gives that pass what the IR's own solver and ownership facts
//! decided, in value terms (no borrow, no copy call, no conversion spelling of an output language).

use super::context::analyze_and_lower;
use super::node::{ir_function_name_from_decl, IrFunction};
use super::safety_type::{BaseType, OwnedType};
use crate::analyzer::AnalyzedFunction;
use crate::parser::ast::core::{Item, Statement};
use crate::parser::{Program, Type};
use crate::typing::declarations::{bounded, Declarations, Home};
use crate::typing::expr_types::{type_constant, type_function};
use crate::typing::typed_body::{ParamUses, Solved, TypedBody, Use, WrongResult};
use crate::typing::value_type::{Core, ValueType, Why};
use std::collections::{BTreeMap, HashMap};

/// The typed bodies of a module: each function (`name` or `Type::name`) and constant.
pub struct TypedModule {
    pub bodies: Vec<(String, TypedBody)>,
    /// The closures that give another type than the program declares where they stand.
    pub wrong_results: Vec<WrongResult>,
}

impl TypedModule {
    /// How many expressions have no full static type, by reason.
    pub fn opaque(&self) -> BTreeMap<Why, usize> {
        let mut counts = BTreeMap::new();
        for why in self
            .bodies
            .iter()
            .flat_map(|(_, b)| b.values())
            .filter_map(|e| e.ty.opaque())
        {
            *counts.entry(why).or_default() += 1;
        }
        counts
    }

    pub fn expressions(&self) -> usize {
        self.bodies.iter().map(|(_, b)| b.len()).sum()
    }
}

/// Type every expression of `program`.
pub fn type_module(program: &Program<'_>) -> Result<TypedModule, String> {
    let context = analyze_and_lower(program).map_err(|e| e.to_string())?;
    Ok(type_analyzed(
        program,
        &context.analyzed,
        &context.module.functions,
    ))
}

/// Type every expression of `program`, which the analyzer and the solver already read: `functions[i]` is the lowered
/// `analyzed[i]`.
pub fn type_analyzed(
    program: &Program<'_>,
    analyzed: &[AnalyzedFunction<'_>],
    functions: &[IrFunction],
) -> TypedModule {
    let declarations = Declarations::of(program);
    let core = super::stdlib_tables::shared_core_surface();
    let mut homes = HashMap::new();
    find_homes(&program.items, &mut homes);
    let elsewhere = Home::default();
    let uses: ParamUses = analyzed
        .iter()
        .zip(functions)
        .map(|(a, f)| (qualified(a), parameter_uses(a, f)))
        .collect();
    let mut bodies = Vec::new();
    let mut wrong_results = Vec::new();
    for (a, f) in analyzed.iter().zip(functions) {
        let home = body_id(&a.decl.body).and_then(|id| homes.get(&id));
        let (body, wrong) = type_function(
            &declarations,
            core,
            &uses,
            &solved(a, f, &declarations),
            &a.decl,
            home.unwrap_or(&elsewhere),
        );
        bodies.push((qualified(a), body));
        wrong_results.extend(wrong);
    }
    constants(&program.items, &mut |name, ty, value| {
        bodies.push((
            name.to_string(),
            type_constant(&declarations, core, &uses, ty, value),
        ))
    });
    TypedModule {
        bodies,
        wrong_results,
    }
}

fn qualified(a: &AnalyzedFunction<'_>) -> String {
    ir_function_name_from_decl(&a.decl.name, a.decl.parent_type.as_deref())
}

/// A body by its first statement: the analyzer hands on the body of a method, not the block it stands in.
fn body_id(body: &[&Statement<'_>]) -> Option<usize> {
    body.first()
        .map(|s| *s as *const Statement<'_> as *const () as usize)
}

/// Where each body of an `impl` block or a trait is declared.
fn find_homes<'p, 'ast>(items: &'p [Item<'ast>], out: &mut HashMap<usize, Home<'p, 'ast>>) {
    for item in items {
        match item {
            Item::Impl { block, .. } => {
                let outer = bounded(&block.type_params, &block.where_clause);
                for id in block.functions.iter().filter_map(|f| body_id(&f.body)) {
                    let of_trait = None;
                    let outer = outer.clone();
                    out.insert(id, Home { outer, of_trait });
                }
            }
            Item::Trait { decl, .. } => {
                for m in &decl.methods {
                    if let Some(id) = m.body.as_deref().and_then(body_id) {
                        let of_trait = Some((decl, m));
                        let outer = Vec::new();
                        out.insert(id, Home { outer, of_trait });
                    }
                }
            }
            Item::Mod { items, .. } => find_homes(items, out),
            _ => {}
        }
    }
}

fn constants<'p, 'ast>(
    items: &'p [Item<'ast>],
    f: &mut dyn FnMut(&'p str, &'p Type, &'p crate::parser::Expression<'ast>),
) {
    for item in items {
        match item {
            Item::Const {
                name, type_, value, ..
            }
            | Item::Static {
                name, type_, value, ..
            } => f(name, type_, value),
            Item::Mod { items, .. } => constants(items, f),
            _ => {}
        }
    }
}

/// What a function does with each parameter, by the solver's decision for it.
fn parameter_uses(a: &AnalyzedFunction<'_>, f: &IrFunction) -> Vec<Use> {
    let receiver = f.param_types.contains_key("self").then_some("self");
    let named = a
        .decl
        .parameters
        .iter()
        .map(|p| p.name.as_str())
        .filter(|n| *n != "self");
    let mode = |n: &str| match f.param_types.get(n).map(|t| &t.ownership) {
        Some(OwnedType::MutRef(_)) => Use::Changed,
        Some(OwnedType::Owned) => Use::Moved,
        _ => Use::Shared,
    };
    receiver.into_iter().chain(named).map(mode).collect()
}

fn solved(a: &AnalyzedFunction<'_>, f: &IrFunction, declarations: &Declarations) -> Solved {
    let ty = |t: &BaseType| value_type(t, declarations);
    let mut s = Solved {
        last_reads: f.last_uses.clone(),
        ..Solved::default()
    };
    s.literals = f.literal_widths.iter().map(|(k, t)| (*k, ty(t))).collect();
    s.locals = BTreeMap::from_iter(f.local_types.clone())
        .iter()
        .map(|(n, t)| (n.clone(), ty(&t.base)))
        .filter(|(_, t)| !t.is_number())
        .collect();
    s.locals.extend(
        f.solver_local_widths
            .iter()
            .map(|(n, t)| (n.clone(), ty(t))),
    );
    s.reads = f
        .use_local_types
        .iter()
        .map(|(k, t)| (*k, ty(&t.base)))
        .filter(|(_, t)| !t.is_number())
        .collect();
    s.reads
        .extend(f.use_widths.iter().map(|(k, t)| (*k, ty(t))));
    s.index_sources = f
        .index_source_widths
        .iter()
        .map(|(k, t)| (*k, ty(t)))
        .collect();
    s.conversions = f
        .usize_conversions
        .iter()
        .map(|(k, t)| (*k, ty(t)))
        .collect();
    let borrowed = |n: &&str| {
        f.param_types
            .get(*n)
            .is_some_and(|t| matches!(t.ownership, OwnedType::Ref(_) | OwnedType::MutRef(_)))
    };
    s.kept_by_caller = a
        .decl
        .parameters
        .iter()
        .map(|p| p.name.as_str())
        .chain(["self"])
        .filter(borrowed)
        .map(str::to_string)
        .collect();
    s.copies = f
        .clone_sites
        .keys()
        .chain(f.element_reads.keys())
        .chain(f.field_copy_sites.keys())
        .copied()
        .collect();
    s
}

/// A solver type in value terms.
fn value_type(t: &BaseType, d: &Declarations) -> ValueType {
    let of = |t: &BaseType| Box::new(value_type(t, d));
    let number = |name: &str| ValueType::number(name).expect("a number type");
    match t {
        BaseType::Unit => ValueType::Unit,
        BaseType::Bool => ValueType::Bool,
        BaseType::Char => ValueType::Char,
        BaseType::String => ValueType::Text,
        BaseType::Usize => ValueType::INDEX,
        BaseType::Isize => number("isize"),
        BaseType::I8 => number("i8"),
        BaseType::I16 => number("i16"),
        BaseType::I32 => number("i32"),
        BaseType::I64 => number("i64"),
        BaseType::I128 => number("i128"),
        BaseType::U8 => number("u8"),
        BaseType::U16 => number("u16"),
        BaseType::U32 => number("u32"),
        BaseType::U64 => number("u64"),
        BaseType::U128 => number("u128"),
        BaseType::F32 => number("f32"),
        BaseType::F64 => number("f64"),
        BaseType::Custom(n) => d.read(&Type::Custom(n.clone()), &[], None),
        BaseType::Vec(t) => ValueType::List(of(t)),
        BaseType::Array(t, n) => ValueType::FixedList(of(t), *n),
        BaseType::Option(t) => ValueType::Optional(of(t)),
        BaseType::Result(t, e) => ValueType::Outcome(of(t), of(e)),
        BaseType::HashMap(k, v) => ValueType::Core(Core::Map, vec![*of(k), *of(v)]),
        BaseType::Tuple(ts) => ValueType::Tuple(ts.iter().map(|t| *of(t)).collect()),
        BaseType::Fn(params, result)
        | BaseType::FunctionPointer {
            params,
            return_type: result,
        } => ValueType::Function {
            params: params.iter().map(|t| *of(t)).collect(),
            result: of(result),
        },
        BaseType::TraitObject(_) | BaseType::ImplTrait(_) => ValueType::Opaque(Why::Trait),
        BaseType::RawPointer { .. } | BaseType::Simd { .. } => ValueType::Opaque(Why::BackendType),
        BaseType::TypeVar(_) | BaseType::Inferred => ValueType::Opaque(Why::Unfixed),
    }
}
