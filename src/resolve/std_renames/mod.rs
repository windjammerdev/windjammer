//! `use std::math::sqrt as root`: inside the file, `root` is only another spelling of `std::math::sqrt`. This pass
//! spells every such name the way a program that had not renamed it would (`math::sqrt`, with the import of `std::math`
//! that goes with it), so everything after it (inference, ownership, the effect analysis, each engine) meets one name
//! for one std item and never has to know that an import renamed it. Where the program uses that plain word for something
//! of its own (its own `mod math`, its own `HashMap`), the name is spelled by its full std path instead.
//!
//! Decided by scope: the renaming import, the block it stands in, and what hides it (a local, a type parameter, an item
//! of the module with the same name). Imports without `as`, and imports of the program's own modules, are left alone.

mod reexports;
#[cfg(test)]
mod tests;

use reexports::{named_imports, StdImports};
pub use reexports::{with_std_names_resolved, ModuleFile, StdReexports};

use crate::parser::ast::core::{
    Decorator, EnumPatternBinding, EnumVariantData, Expression, FunctionDecl, ImplBlock, Item,
    MatchArm, Parameter, Pattern, Program, SelectArm, Statement, TraitDecl,
};
use crate::parser::ast::owner::{AstBuilder, AstOwner};
use crate::parser::ast::types::{AssociatedType, Type, TypeParam};
use crate::stdlib_surface::std_functions;
use std::collections::{HashMap, HashSet};

type Expr = &'static Expression<'static>;
type Stmt = &'static Statement<'static>;
type Block = Vec<Stmt>;

/// The std path a renaming import gives a new name to: `use std::m::f as g` -> `("g", "std::m::f")`.
pub fn renamed_std_import<'a>(
    path: &[String],
    alias: Option<&'a str>,
) -> Option<(&'a str, String)> {
    let alias = alias?;
    (path.first().is_some_and(|root| root == "std")
        && path.len() > 1
        && path.last().is_some_and(|last| last != alias))
    .then(|| (alias, path.join("::")))
}

/// `program` with every name a `use std::.. as ..` introduces replaced by the std item's own name.
pub fn by_std_path(program: Program<'static>) -> Program<'static> {
    with_renames_resolved(&program).unwrap_or(program)
}

/// [`by_std_path`] of a program that is kept as written too; `None` when it uses no such name.
pub fn with_renames_resolved(program: &Program<'static>) -> Option<Program<'static>> {
    resolved(program, &StdImports::default())
}

fn resolved(program: &Program<'static>, imports: &StdImports<'_>) -> Option<Program<'static>> {
    let mut pass = Pass {
        ast: AstBuilder::new(),
        scopes: Vec::new(),
        changes: 0,
        words: Words::default(),
        reading: true,
        imports,
    };
    let items = pass.module(&program.items);
    if pass.changes == 0 {
        return None;
    }
    let built = pass.ast.finish();
    Some(Program::with_owner(
        items,
        AstOwner::merge([program.owner(), &built]),
    ))
}

/// The names one module, function or block adds.
#[derive(Default)]
struct Scope {
    /// Name given by a renaming import -> how the std item is spelled.
    renamed: HashMap<String, Spelling>,
    /// Locals (a value of that name is the local), and names of any kind that the module or a type parameter declares.
    locals: HashSet<String>,
    declared: HashSet<String>,
}

/// How a std item that the program renames is spelled in the resolved program.
#[derive(Clone)]
struct Spelling {
    name: String,
    /// The import that brings the first word of `name` in; `None` when `name` is the full std path.
    import: Option<Vec<String>>,
}

/// The words a module uses, which decide whether a std item's plain name is free in it.
#[derive(Default)]
struct Words {
    /// Every name that starts a path, is bound by a pattern or a parameter, or is declared in the module.
    used: HashSet<String>,
    /// The items the module declares.
    declared: HashSet<String>,
    /// The plain imports of the module: name -> path, `None` for a name that two different imports bind.
    imported: HashMap<String, Option<String>>,
    /// The plain name of a renamed std item -> the path it stands for in this module.
    claimed: HashMap<String, String>,
    /// Does the module rename a std item, or hold an inline module?
    renames: bool,
}

impl Words {
    fn declares(&self, name: &str) -> bool {
        self.declared.contains(name)
    }
}

struct Pass<'r> {
    imports: &'r StdImports<'r>,
    ast: AstBuilder,
    scopes: Vec<Scope>,
    /// The words of the module being walked.
    words: Words,
    /// First walk of a module: only its words are read.
    reading: bool,
    /// Names replaced so far: a node under which this did not move is kept as it is.
    changes: usize,
}

/// What the `use` declarations of one scope rename: new name and std path. A name that two of them bind stands for neither,
/// and so does a name that two globs bring in as different items.
fn renames<'u>(
    uses: impl Iterator<Item = (&'u [String], Option<&'u str>)> + Clone,
    imports: &StdImports<'_>,
) -> Vec<(String, String)> {
    let globbed: Vec<(String, Option<String>)> = uses
        .clone()
        .flat_map(|(path, _)| imports.glob(path))
        .collect();
    let mut meanings: HashMap<&str, HashSet<Option<&str>>> = HashMap::new();
    for (name, std) in &globbed {
        meanings.entry(name).or_default().insert(std.as_deref());
    }
    let globs: Vec<(String, String)> = globbed
        .iter()
        .filter(|(name, _)| meanings.get(name.as_str()).is_some_and(|m| m.len() == 1))
        .filter_map(|(name, std)| Some((name.clone(), std.clone()?)))
        .collect();
    let bound: Vec<(String, String)> = uses
        .flat_map(|(path, alias)| named_imports(path, alias))
        .collect();
    let mut times: HashMap<&str, usize> = HashMap::new();
    for (name, _) in &bound {
        *times.entry(name).or_default() += 1;
    }
    let once = bound
        .iter()
        .filter(|(name, _)| times.get(name.as_str()) == Some(&1));
    let named =
        once.filter_map(|(name, path)| imports.renamed(name, path).map(|std| (name.clone(), std)));
    // a name written in a `use` hides one that a glob brings in
    named
        .chain(
            globs
                .iter()
                .filter(|(name, _)| !times.contains_key(name.as_str()))
                .cloned(),
        )
        .collect()
}

/// Does the parser give `word` a type of its own (`Option<T>` is `Type::Option`)? A type that merely has such a name
/// (`std::io::Result`) cannot be written by that word.
fn is_language_type(word: &str) -> bool {
    let tokens = crate::lexer::Lexer::new(&format!("{word}<A>")).tokenize_with_locations();
    !matches!(crate::parser::Parser::new(tokens).parse_type(), Ok(Type::Parameterized(name, _)) if name == word)
}

pub(super) fn item_name<'a>(item: &'a Item<'_>) -> Option<&'a str> {
    match item {
        Item::Function { decl, .. } => Some(&decl.name),
        Item::Struct { decl, .. } => Some(&decl.name),
        Item::Enum { decl, .. } => Some(&decl.name),
        Item::Trait { decl, .. } => Some(&decl.name),
        Item::Const { name, .. } | Item::Static { name, .. } | Item::ExternLet { name, .. } => {
            Some(name)
        }
        Item::Mod { name, .. } | Item::BoundAlias { name, .. } | Item::TypeAlias { name, .. } => {
            Some(name)
        }
        Item::Impl { .. } | Item::Use { .. } | Item::Macro { .. } => None,
    }
}

impl Pass<'_> {
    /// Run `f` in a scope of its own that starts with `scope`.
    fn within<T>(&mut self, scope: Scope, f: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(scope);
        let out = f(self);
        self.scopes.pop();
        out
    }

    fn bind(&mut self, name: &str) {
        if self.reading {
            self.words.used.insert(name.to_string());
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.locals.insert(name.to_string());
        }
    }

    /// The std item `name` stands for here; `as_value` when it is written alone in an expression, where a local hides it.
    fn target(&mut self, name: &str, as_value: bool) -> Option<Spelling> {
        if self.reading {
            if !self.words.used.contains(name) {
                self.words.used.insert(name.to_string());
            }
            return None;
        }
        for scope in self.scopes.iter().rev() {
            if (as_value && scope.locals.contains(name)) || scope.declared.contains(name) {
                return None;
            }
            if let Some(spelling) = scope.renamed.get(name) {
                return Some(spelling.clone());
            }
        }
        None
    }

    /// The scope of the `use` declarations of a module or a block.
    fn import_scope<'u>(
        &mut self,
        uses: impl Iterator<Item = (&'u [String], Option<&'u str>)> + Clone,
    ) -> Scope {
        if self.reading {
            for (name, path) in uses
                .clone()
                .filter(|(_, alias)| alias.is_none())
                .flat_map(|(path, alias)| named_imports(path, alias))
            {
                let path = self.imports.meaning(path);
                let known = self
                    .words
                    .imported
                    .entry(name)
                    .or_insert_with(|| Some(path.clone()));
                if known.as_ref() != Some(&path) {
                    *known = None;
                }
            }
            for (_, alias) in uses.clone() {
                self.words.used.extend(alias.map(str::to_string));
            }
        }
        let renamed = renames(uses, self.imports);
        self.words.renames |= !renamed.is_empty();
        let spelled: Vec<(String, Spelling)> = renamed
            .into_iter()
            .map(|(name, path)| (name, self.spelling(path)))
            .collect();
        // a re-exported type imported by its own name is spelled as it stands
        Scope {
            renamed: spelled
                .into_iter()
                .filter(|(name, s)| s.name != *name)
                .collect(),
            ..Scope::default()
        }
    }

    /// How `path` is spelled in this module: a function through its module, everything else by its own name, as long as
    /// the program does not use that word for something else.
    fn spelling(&mut self, path: String) -> Spelling {
        let segments: Vec<&str> = path.split("::").collect();
        let through_module = matches!(segments[..], [_, module, name] if std_functions::exists(module, name) == Some(true));
        let import = &segments[..segments.len() - usize::from(through_module)];
        let word = import[import.len() - 1].to_string();
        let import_path = import.join("::");
        let words = &mut self.words;
        let free = !is_language_type(&word)
            && match words.imported.get(&word) {
                Some(bound) => bound.as_ref() == Some(&import_path) && !words.declares(&word),
                None => !words.used.contains(&word),
            }
            && *words
                .claimed
                .entry(word.clone())
                .or_insert_with(|| import_path.clone())
                == import_path;
        if !free {
            return Spelling {
                name: path,
                import: None,
            };
        }
        Spelling {
            name: if through_module {
                format!("{word}::{}", segments[segments.len() - 1])
            } else {
                word
            },
            import: Some(import.iter().map(|s| s.to_string()).collect()),
        }
    }

    /// The imports that the spellings of `scope` need and the scope does not have.
    fn missing_imports<'u>(
        &self,
        scope: &Scope,
        uses: impl Iterator<Item = (&'u [String], Option<&'u str>)>,
    ) -> Vec<Vec<String>> {
        let plain = uses
            .filter(|(_, alias)| alias.is_none())
            .flat_map(|(path, alias)| named_imports(path, alias));
        let present: HashSet<(String, String)> = plain
            .map(|(name, path)| (name, self.imports.meaning(path)))
            .collect();
        let is_present = |path: &Vec<String>| {
            path.last()
                .is_some_and(|name| present.contains(&(name.clone(), path.join("::"))))
        };
        let mut out: Vec<Vec<String>> = scope
            .renamed
            .values()
            .filter_map(|s| s.import.clone())
            .filter(|p| !is_present(p))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Every path in `text` that starts at a renamed name, spelled from std: `Dict<string, m::Value>`, `Dict::new`,
    /// `m.Value`. Names after `::` or `.` belong to the path before them.
    fn text(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        let mut head = true;
        while let Some(c) = rest.chars().next() {
            let word = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            if word == 0 {
                head = !(rest.starts_with("::") || c == '.' || c == '\'');
                let step = if rest.starts_with("::") {
                    2
                } else {
                    c.len_utf8()
                };
                // `Dict::<int>::new`: a generic argument starts a path of its own, the `::` before `new` does not
                out.push_str(&rest[..step]);
                rest = &rest[step..];
                continue;
            }
            let (name, after) = rest.split_at(word);
            rest = after;
            let target = if head { self.target(name, false) } else { None };
            match target {
                Some(spelling) => {
                    self.changes += 1;
                    out.push_str(&spelling.name);
                    if let Some(member) =
                        rest.strip_prefix('.').filter(|_| spelling.import.is_none())
                    {
                        out.push_str("::");
                        rest = member;
                        head = false;
                        continue;
                    }
                }
                None => out.push_str(name),
            }
            head = true;
        }
        out
    }

    fn module(&mut self, items: &[Item<'static>]) -> Vec<Item<'static>> {
        let uses = items.iter().filter_map(|i| match i {
            Item::Use { path, alias, .. } => Some((path.as_slice(), alias.as_deref())),
            _ => None,
        });
        let declared: HashSet<String> = items
            .iter()
            .filter_map(item_name)
            .map(str::to_string)
            .collect();
        // a module starts afresh: the imports of the module around it are not in scope inside it
        let outer = (
            std::mem::take(&mut self.scopes),
            std::mem::take(&mut self.words),
            std::mem::replace(&mut self.reading, true),
        );
        self.words.used.extend(declared.iter().cloned());
        self.words.declared = declared.clone();
        let scope = self.import_scope(uses.clone());
        self.scopes = vec![Scope {
            declared: declared.clone(),
            ..scope
        }];
        items.iter().for_each(|i| drop(self.item(i)));
        self.reading = false;
        let mut out = items.to_vec();
        if self.words.renames {
            self.words.claimed.clear();
            let scope = self.import_scope(uses.clone());
            let missing = self.missing_imports(&scope, uses);
            // a program may name the types of an imported module without a word of it (`Response` with `std::http`)
            self.changes += missing.iter().filter(|path| path.len() == 2).count();
            self.scopes = vec![Scope { declared, ..scope }];
            out = items.iter().map(|i| self.item(i)).collect();
            if self.changes > 0 {
                let at = items
                    .iter()
                    .position(|i| matches!(i, Item::Use { .. }))
                    .unwrap_or(0);
                let added = missing.into_iter().map(|path| Item::Use {
                    path,
                    alias: None,
                    is_pub: false,
                    location: None,
                });
                out.splice(at..at, added);
            }
        }
        (self.scopes, self.words, self.reading) = outer;
        out
    }

    fn item(&mut self, item: &Item<'static>) -> Item<'static> {
        match item.clone() {
            Item::Function { decl, location } => Item::Function {
                decl: self.function(decl),
                location,
            },
            Item::Struct { mut decl, location } => {
                self.with_type_params(&decl.type_params.clone(), |p| {
                    p.type_params(&mut decl.type_params);
                    p.where_clause(&mut decl.where_clause);
                    for f in &mut decl.fields {
                        f.field_type = p.ty(&f.field_type);
                        p.decorators(&mut f.decorators);
                    }
                    if let Some(tuple) = &mut decl.tuple_fields {
                        tuple.iter_mut().for_each(|t| *t = p.ty(t));
                    }
                    p.decorators(&mut decl.decorators);
                });
                Item::Struct { decl, location }
            }
            Item::Enum { mut decl, location } => {
                self.with_type_params(&decl.type_params.clone(), |p| {
                    p.type_params(&mut decl.type_params);
                    for v in &mut decl.variants {
                        match &mut v.data {
                            EnumVariantData::Unit => {}
                            EnumVariantData::Tuple(ts) => ts.iter_mut().for_each(|t| *t = p.ty(t)),
                            EnumVariantData::Struct(fs) => {
                                fs.iter_mut().for_each(|(_, t)| *t = p.ty(t))
                            }
                        }
                    }
                });
                Item::Enum { decl, location }
            }
            Item::Trait { decl, location } => Item::Trait {
                decl: self.trait_decl(decl),
                location,
            },
            Item::Impl { block, location } => Item::Impl {
                block: self.impl_block(block),
                location,
            },
            Item::Const {
                name,
                is_pub,
                type_,
                value,
                location,
            } => Item::Const {
                name,
                is_pub,
                type_: self.ty(&type_),
                value: self.expr(value),
                location,
            },
            Item::Static {
                name,
                mutable,
                type_,
                value,
                location,
            } => Item::Static {
                name,
                mutable,
                type_: self.ty(&type_),
                value: self.expr(value),
                location,
            },
            Item::Macro {
                doc_comment,
                expr,
                location,
            } => Item::Macro {
                doc_comment,
                expr: self.expr(expr),
                location,
            },
            Item::ExternLet {
                name,
                type_,
                mut decorators,
                is_pub,
                location,
            } => {
                self.decorators(&mut decorators);
                Item::ExternLet {
                    name,
                    type_: self.ty(&type_),
                    decorators,
                    is_pub,
                    location,
                }
            }
            // an inline module is walked once, after the words of the module around it are known
            Item::Mod {
                name,
                items,
                is_public,
                location,
            } if self.reading => {
                self.words.renames = true;
                Item::Mod {
                    name,
                    items,
                    is_public,
                    location,
                }
            }
            Item::Mod {
                name,
                items,
                is_public,
                location,
            } => Item::Mod {
                name,
                items: self.module(&items),
                is_public,
                location,
            },
            Item::BoundAlias {
                name,
                traits,
                location,
            } => Item::BoundAlias {
                name,
                traits: traits.iter().map(|t| self.text(t)).collect(),
                location,
            },
            Item::TypeAlias {
                name,
                mut type_params,
                target,
                is_pub,
                location,
            } => {
                let target = self.with_type_params(&type_params.clone(), |p| {
                    p.type_params(&mut type_params);
                    p.ty(&target)
                });
                Item::TypeAlias {
                    name,
                    type_params,
                    target,
                    is_pub,
                    location,
                }
            }
            // the import stays as written: a `pub use` is what other modules import, and the Rust backend prints the
            // program's own name for the item it renames
            keep @ Item::Use { .. } => keep,
        }
    }

    fn with_type_params<T>(&mut self, params: &[TypeParam], f: impl FnOnce(&mut Self) -> T) -> T {
        if self.reading {
            self.words
                .used
                .extend(params.iter().map(|p| p.name.clone()));
        }
        self.within(
            Scope {
                declared: params.iter().map(|p| p.name.clone()).collect(),
                ..Scope::default()
            },
            f,
        )
    }

    fn type_params(&mut self, params: &mut [TypeParam]) {
        params
            .iter_mut()
            .flat_map(|p| &mut p.bounds)
            .for_each(|b| *b = self.text(b));
    }

    fn where_clause(&mut self, clause: &mut [(String, Vec<String>)]) {
        clause
            .iter_mut()
            .flat_map(|(_, bounds)| bounds)
            .for_each(|b| *b = self.text(b));
    }

    fn decorators(&mut self, decorators: &mut [Decorator<'static>]) {
        decorators
            .iter_mut()
            .flat_map(|d| &mut d.arguments)
            .for_each(|(_, e)| *e = self.expr(e));
    }

    fn associated(&mut self, types: &mut [AssociatedType]) {
        types
            .iter_mut()
            .filter_map(|t| t.concrete_type.as_mut())
            .for_each(|t| *t = self.ty(t));
    }

    fn parameters(&mut self, params: &mut [Parameter<'static>]) {
        for p in params {
            p.type_ = self.ty(&p.type_);
            self.decorators(&mut p.decorators);
            self.bind(&p.name);
            p.pattern = p.pattern.take().map(|pat| self.pattern(&pat));
        }
    }

    fn function(&mut self, mut decl: FunctionDecl<'static>) -> FunctionDecl<'static> {
        self.with_type_params(&decl.type_params.clone(), |p| {
            p.type_params(&mut decl.type_params);
            p.where_clause(&mut decl.where_clause);
            p.decorators(&mut decl.decorators);
            p.decorators(&mut decl.return_decorators);
            p.parameters(&mut decl.parameters);
            decl.return_type = decl.return_type.take().map(|t| p.ty(&t));
            decl.parent_type = decl.parent_type.take().map(|t| p.text(&t));
            decl.impl_trait = decl.impl_trait.take().map(|t| p.text(&t));
            decl.body = p.block(&decl.body);
        });
        decl
    }

    fn trait_decl(&mut self, mut decl: TraitDecl<'static>) -> TraitDecl<'static> {
        let generics = Scope {
            declared: decl.generics.iter().cloned().collect(),
            ..Scope::default()
        };
        self.within(generics, |p| {
            decl.supertraits.iter_mut().for_each(|t| *t = p.text(t));
            p.associated(&mut decl.associated_types);
            p.decorators(&mut decl.decorators);
            for m in &mut decl.methods {
                p.with_type_params(&m.type_params.clone(), |p| {
                    p.type_params(&mut m.type_params);
                    p.decorators(&mut m.decorators);
                    p.parameters(&mut m.parameters);
                    m.return_type = m.return_type.take().map(|t| p.ty(&t));
                    m.body = m.body.take().map(|b| p.block(&b));
                });
            }
        });
        decl
    }

    fn impl_block(&mut self, mut block: ImplBlock<'static>) -> ImplBlock<'static> {
        self.with_type_params(&block.type_params.clone(), |p| {
            p.type_params(&mut block.type_params);
            p.where_clause(&mut block.where_clause);
            block.type_name = p.text(&block.type_name);
            block.target_type_args.iter_mut().for_each(|t| *t = p.ty(t));
            block.trait_name = block.trait_name.take().map(|t| p.text(&t));
            block
                .trait_type_args
                .iter_mut()
                .flatten()
                .for_each(|t| *t = p.ty(t));
            p.associated(&mut block.associated_types);
            p.decorators(&mut block.decorators);
            block.functions = std::mem::take(&mut block.functions)
                .into_iter()
                .map(|f| p.function(f))
                .collect();
        });
        block
    }

    fn ty(&mut self, ty: &Type) -> Type {
        ty.map_names(&mut |name| self.text(name))
    }

    /// A block: its imports hold for all of it, its locals from where they stand.
    fn block(&mut self, stmts: &[Stmt]) -> Block {
        let uses = stmts.iter().filter_map(|s| match s {
            Statement::Use { path, alias, .. } => Some((path.as_slice(), alias.as_deref())),
            _ => None,
        });
        let scope = self.import_scope(uses.clone());
        let missing = self.missing_imports(&scope, uses);
        let mut out: Block = Vec::with_capacity(stmts.len() + missing.len());
        if !self.reading {
            self.changes += missing.len();
            out.extend(missing.into_iter().map(|path| {
                self.ast.stmt(Statement::Use {
                    path,
                    alias: None,
                    is_pub: false,
                    location: None,
                })
            }));
        }
        self.within(scope, |p| out.extend(stmts.iter().map(|s| p.stmt(s))));
        out
    }

    fn stmt(&mut self, stmt: Stmt) -> Stmt {
        let before = self.changes;
        let node = match stmt.clone() {
            Statement::Let {
                pattern,
                mutable,
                type_,
                value,
                else_block,
                location,
            } => {
                let value = self.expr(value);
                let type_ = type_.map(|t| self.ty(&t));
                let else_block = else_block.map(|b| self.block(&b));
                Statement::Let {
                    pattern: self.pattern(&pattern),
                    mutable,
                    type_,
                    value,
                    else_block,
                    location,
                }
            }
            Statement::Const {
                name,
                type_,
                value,
                location,
            } => {
                let (type_, value) = (self.ty(&type_), self.expr(value));
                self.bind(&name);
                Statement::Const {
                    name,
                    type_,
                    value,
                    location,
                }
            }
            Statement::Static {
                name,
                mutable,
                type_,
                value,
                location,
            } => {
                let (type_, value) = (self.ty(&type_), self.expr(value));
                self.bind(&name);
                Statement::Static {
                    name,
                    mutable,
                    type_,
                    value,
                    location,
                }
            }
            Statement::Assignment {
                target,
                value,
                compound_op,
                location,
            } => Statement::Assignment {
                target: self.expr(target),
                value: self.expr(value),
                compound_op,
                location,
            },
            Statement::Return { value, location } => Statement::Return {
                value: value.map(|v| self.expr(v)),
                location,
            },
            Statement::Expression { expr, location } => Statement::Expression {
                expr: self.expr(expr),
                location,
            },
            Statement::If {
                condition,
                then_block,
                else_block,
                location,
            } => Statement::If {
                condition: self.expr(condition),
                then_block: self.block(&then_block),
                else_block: else_block.map(|b| self.block(&b)),
                location,
            },
            Statement::Match {
                value,
                arms,
                location,
                origin,
            } => Statement::Match {
                value: self.expr(value),
                arms: arms.iter().map(|a| self.arm(a)).collect(),
                location,
                origin,
            },
            Statement::For {
                pattern,
                iterable,
                body,
                label,
                location,
            } => {
                let iterable = self.expr(iterable);
                self.within(Scope::default(), |p| Statement::For {
                    pattern: p.pattern(&pattern),
                    iterable,
                    body: p.block(&body),
                    label,
                    location,
                })
            }
            Statement::Loop {
                body,
                label,
                location,
            } => Statement::Loop {
                body: self.block(&body),
                label,
                location,
            },
            Statement::While {
                condition,
                body,
                label,
                location,
            } => Statement::While {
                condition: self.expr(condition),
                body: self.block(&body),
                label,
                location,
            },
            Statement::Defer {
                statement,
                location,
            } => Statement::Defer {
                statement: self.stmt(statement),
                location,
            },
            Statement::Break {
                label,
                value,
                location,
            } => Statement::Break {
                label,
                value: value.map(|v| self.expr(v)),
                location,
            },
            keep @ (Statement::Continue { .. } | Statement::Use { .. }) => keep,
        };
        if self.changes == before {
            stmt
        } else {
            self.ast.stmt(node)
        }
    }

    fn arm(&mut self, arm: &MatchArm<'static>) -> MatchArm<'static> {
        self.within(Scope::default(), |p| MatchArm {
            pattern: p.pattern(&arm.pattern),
            guard: arm.guard.map(|g| p.expr(g)),
            body: p.expr(arm.body),
            end_location: arm.end_location.clone(),
        })
    }

    /// The pattern with the enum it names spelled from std; what it binds is a local from here on.
    fn pattern(&mut self, pattern: &Pattern<'static>) -> Pattern<'static> {
        match pattern {
            Pattern::Identifier(name)
            | Pattern::Ref(name)
            | Pattern::RefMut(name)
            | Pattern::MutBinding(name) => {
                self.bind(name);
                pattern.clone()
            }
            Pattern::EnumVariant(name, binding) => {
                let binding = match binding {
                    EnumPatternBinding::Single(name) => {
                        self.bind(name);
                        binding.clone()
                    }
                    EnumPatternBinding::Tuple(ps) => {
                        EnumPatternBinding::Tuple(ps.iter().map(|p| self.pattern(p)).collect())
                    }
                    EnumPatternBinding::Struct(fields, open) => EnumPatternBinding::Struct(
                        fields
                            .iter()
                            .map(|(f, p)| (f.clone(), self.pattern(p)))
                            .collect(),
                        *open,
                    ),
                    EnumPatternBinding::None | EnumPatternBinding::Wildcard => binding.clone(),
                };
                Pattern::EnumVariant(self.text(name), binding)
            }
            Pattern::Tuple(ps) => Pattern::Tuple(ps.iter().map(|p| self.pattern(p)).collect()),
            Pattern::Or(ps) => Pattern::Or(ps.iter().map(|p| self.pattern(p)).collect()),
            Pattern::Reference(p) => {
                let before = self.changes;
                let inner = self.pattern(p);
                Pattern::Reference(if self.changes == before {
                    p
                } else {
                    self.ast.pattern(inner)
                })
            }
            Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => pattern.clone(),
        }
    }

    fn exprs(&mut self, es: &[Expr]) -> Vec<Expr> {
        es.iter().map(|e| self.expr(e)).collect()
    }

    fn arguments(&mut self, args: &[(Option<String>, Expr)]) -> Vec<(Option<String>, Expr)> {
        args.iter()
            .map(|(label, e)| (label.clone(), self.expr(e)))
            .collect()
    }

    /// The std module `e` names by a renamed import (`m` after `use std::math as m`), where it is spelled by its full
    /// path: what follows a `.` is its item.
    fn renamed_module(&mut self, e: &Expression<'_>) -> Option<String> {
        let Expression::Identifier { name, .. } = e else {
            return None;
        };
        self.target(name, true)
            .filter(|s| s.import.is_none() && s.name.matches("::").count() == 1)
            .map(|s| s.name)
    }

    fn expr(&mut self, expr: Expr) -> Expr {
        let before = self.changes;
        let node = match expr.clone() {
            Expression::Literal { .. } => return expr,
            Expression::Identifier { name, location } => {
                if !name.contains("::") && self.target(&name, true).is_none() {
                    return expr;
                }
                Expression::Identifier {
                    name: self.text(&name),
                    location,
                }
            }
            Expression::Binary {
                left,
                op,
                right,
                location,
            } => Expression::Binary {
                left: self.expr(left),
                op,
                right: self.expr(right),
                location,
            },
            Expression::Unary {
                op,
                operand,
                location,
            } => Expression::Unary {
                op,
                operand: self.expr(operand),
                location,
            },
            Expression::Call {
                function,
                arguments,
                location,
            } => Expression::Call {
                function: self.expr(function),
                arguments: self.arguments(&arguments),
                location,
            },
            Expression::MethodCall {
                object,
                method,
                type_args,
                arguments,
                location,
            } => {
                let arguments = self.arguments(&arguments);
                let type_args =
                    type_args.map(|ts| ts.iter().map(|t| self.ty(t)).collect::<Vec<_>>());
                match self.renamed_module(object) {
                    // `m.sqrt(x)` is the call `m::sqrt(x)`
                    Some(module) if type_args.is_none() => {
                        self.changes += 1;
                        // the call stands where `m` stands
                        let mut function = object.clone();
                        if let Expression::Identifier { name, .. } = &mut function {
                            *name = format!("{module}::{method}");
                        }
                        let function = self.ast.expr(function);
                        Expression::Call {
                            function,
                            arguments,
                            location,
                        }
                    }
                    _ => Expression::MethodCall {
                        object: self.expr(object),
                        method,
                        type_args,
                        arguments,
                        location,
                    },
                }
            }
            Expression::FieldAccess {
                object,
                field,
                location,
            } => match self.renamed_module(object) {
                Some(module) => {
                    self.changes += 1;
                    Expression::Identifier {
                        name: format!("{module}::{field}"),
                        location,
                    }
                }
                None => Expression::FieldAccess {
                    object: self.expr(object),
                    field,
                    location,
                },
            },
            Expression::StructLiteral {
                name,
                fields,
                location,
            } => {
                let fields = fields
                    .iter()
                    .map(|(f, e)| (f.clone(), self.expr(e)))
                    .collect();
                Expression::StructLiteral {
                    name: self.text(&name),
                    fields,
                    location,
                }
            }
            Expression::MapLiteral { pairs, location } => Expression::MapLiteral {
                pairs: pairs
                    .iter()
                    .map(|(k, v)| (self.expr(k), self.expr(v)))
                    .collect(),
                location,
            },
            Expression::Range {
                start,
                end,
                inclusive,
                location,
            } => Expression::Range {
                start: self.expr(start),
                end: self.expr(end),
                inclusive,
                location,
            },
            Expression::Closure {
                parameters,
                body,
                location,
            } => self.within(Scope::default(), |p| {
                let parameters = parameters
                    .iter()
                    .map(|text| p.closure_parameter(text))
                    .collect();
                Expression::Closure {
                    parameters,
                    body: p.expr(body),
                    location,
                }
            }),
            Expression::Cast {
                expr,
                type_,
                wrapping,
                location,
            } => Expression::Cast {
                expr: self.expr(expr),
                type_: self.ty(&type_),
                wrapping,
                location,
            },
            Expression::Index {
                object,
                index,
                location,
            } => Expression::Index {
                object: self.expr(object),
                index: self.expr(index),
                location,
            },
            Expression::Tuple { elements, location } => Expression::Tuple {
                elements: self.exprs(&elements),
                location,
            },
            Expression::Array { elements, location } => Expression::Array {
                elements: self.exprs(&elements),
                location,
            },
            Expression::MacroInvocation {
                name,
                args,
                delimiter,
                is_repeat,
                location,
            } => Expression::MacroInvocation {
                name,
                args: self.exprs(&args),
                delimiter,
                is_repeat,
                location,
            },
            Expression::TryOp { expr, location } => Expression::TryOp {
                expr: self.expr(expr),
                location,
            },
            Expression::Await { expr, location } => Expression::Await {
                expr: self.expr(expr),
                location,
            },
            Expression::AsyncCall { expr, location } => Expression::AsyncCall {
                expr: self.expr(expr),
                location,
            },
            Expression::SpawnCall { expr, location } => Expression::SpawnCall {
                expr: self.expr(expr),
                location,
            },
            Expression::Scope { body, location } => Expression::Scope {
                body: self.expr(body),
                location,
            },
            Expression::Select { arms, location } => {
                let arms = arms.iter().map(|a| {
                    self.within(Scope::default(), |p| SelectArm {
                        kind: a.kind,
                        source: a.source.map(|s| p.expr(s)),
                        pattern: p.pattern(&a.pattern),
                        body: p.expr(a.body),
                    })
                });
                Expression::Select {
                    arms: arms.collect(),
                    location,
                }
            }
            Expression::Block {
                statements,
                is_unsafe,
                location,
            } => Expression::Block {
                statements: self.block(&statements),
                is_unsafe,
                location,
            },
        };
        if self.changes == before {
            expr
        } else {
            self.ast.expr(node)
        }
    }

    /// `x`, `x: Dict<int, int>` or `(a, b)`: binds the names, and spells the type from std.
    fn closure_parameter(&mut self, text: &str) -> String {
        let (names, ty) = match text.split_once(": ") {
            Some((name, ty)) => (name, Some(self.text(ty))),
            None => (text, None),
        };
        names
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|n| !n.is_empty())
            .for_each(|n| self.bind(n));
        match ty {
            Some(ty) => format!("{names}: {ty}"),
            None => text.to_string(),
        }
    }
}
