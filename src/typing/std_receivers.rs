//! The types the std modules declare (`std/**/*.wj`: `pub struct TcpStream`, `impl TcpStream { fn read(&mut self, ..) }`)
//! and what each of their methods is declared to do with its receiver and to return, for the checks that must know
//! whether a call changes the value it is made on. The core types (`Vec`, `HashMap`, ..) are not among them, wherever std
//! declares one too: `core_surface` owns those.
//!
//! A std type has one name here, `std::<module>::<Type>`, however a program writes it (`TcpStream`, `net::TcpStream`, an
//! alias), so it never meets a type of the same last name that a program declares. A module is parsed the first time a
//! type of it is asked for: a program pays for the std modules it reaches.

use super::core_surface::{substitute, surface_type_name};
use crate::lexer::Token;
use crate::parser::ast::core::{FunctionDecl, Item, Parameter, Program};
use crate::parser::ast::ownership::OwnershipHint;
use crate::parser::Type;
use crate::type_classification::type_name_leaf;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

/// One callable as it is declared or as the ownership solver decided it.
#[derive(Debug, Clone, PartialEq)]
pub struct Callable {
    /// The receiver is `&mut self`.
    pub changes_receiver: bool,
    /// Declared with a `self` receiver.
    pub has_self: bool,
    /// Per value parameter (receiver excluded): lent for change (`&mut`).
    pub lends_param: Vec<bool>,
    /// The declared result type (`Self` replaced by the impl type).
    pub ret: Option<Type>,
}

/// One type of a std module.
#[derive(Debug, Default)]
pub struct StdType {
    /// Its one name: `std::<module>::<Type>`.
    pub path: String,
    /// `None`: two declarations of the method disagree (not decided).
    methods: HashMap<String, Option<Callable>>,
}

impl StdType {
    pub fn method(&self, name: &str) -> Option<&Callable> {
        self.methods.get(name)?.as_ref()
    }

    /// Every decided method, by name.
    #[cfg(test)]
    pub(crate) fn methods(&self) -> impl Iterator<Item = (&str, &Callable)> {
        self.methods
            .iter()
            .filter_map(|(n, c)| Some((n.as_str(), c.as_ref()?)))
    }
}

type Types = BTreeMap<String, StdType>;

/// The types of every std module, by module and name.
pub struct StdReceivers {
    modules: BTreeMap<String, (Vec<String>, OnceLock<Types>)>,
}

/// The std module a file belongs to: `net/mod.wj` and `net.wj` are `net`, `sync/atomic.wj` is `sync`.
fn module_of(path: &str) -> &str {
    path.split('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".wj")
}

impl StdReceivers {
    /// `sources`: every std file as `(path relative to std/, text)`.
    pub fn over(sources: impl IntoIterator<Item = (String, String)>) -> StdReceivers {
        let mut modules: BTreeMap<String, (Vec<String>, OnceLock<Types>)> = BTreeMap::new();
        for (path, text) in sources {
            modules
                .entry(module_of(&path).to_string())
                .or_default()
                .0
                .push(text);
        }
        StdReceivers { modules }
    }

    /// Every type of every std module.
    #[cfg(test)]
    pub(crate) fn all(&self) -> impl Iterator<Item = &StdType> {
        self.modules.iter().flat_map(|(module, (texts, types))| {
            types.get_or_init(|| declared(module, texts)).values()
        })
    }

    /// The type `path` names, a full path outside of the program: `std::net::TcpStream`, or through a file of the module
    /// (`std::sync::atomic::AtomicI64`). `None` for a core type and for anything std does not declare.
    pub fn named(&self, path: &str) -> Option<&StdType> {
        let (module, rest) = path.strip_prefix("std::")?.split_once("::")?;
        let name = rest.rsplit("::").next()?;
        // answered without reading the module
        if is_core(name) {
            return None;
        }
        let (texts, types) = self.modules.get(module)?;
        types.get_or_init(|| declared(module, texts)).get(name)
    }
}

/// `t` with every named type `f` answers for replaced by its answer. `f` is given the name and its type arguments, which
/// are already replaced.
pub fn rename(t: &Type, f: &dyn Fn(&str, &[Type]) -> Option<Type>) -> Type {
    let one = |x: &Type| Box::new(rename(x, f));
    let all = |xs: &[Type]| xs.iter().map(|x| rename(x, f)).collect::<Vec<_>>();
    match t {
        Type::Custom(n) => f(n, &[]).unwrap_or_else(|| t.clone()),
        Type::Parameterized(n, args) => {
            let args = all(args);
            f(n, &args).unwrap_or_else(|| Type::Parameterized(n.clone(), args))
        }
        Type::Option(x) => Type::Option(one(x)),
        Type::Result(a, b) => Type::Result(one(a), one(b)),
        Type::Vec(x) => Type::Vec(one(x)),
        Type::Array(x, n) => Type::Array(one(x), *n),
        Type::Reference(x) => Type::Reference(one(x)),
        Type::MutableReference(x) => Type::MutableReference(one(x)),
        Type::Tuple(xs) => Type::Tuple(all(xs)),
        other => other.clone(),
    }
}

/// The type named `path` with the arguments `args`.
pub fn applied(path: String, args: &[Type]) -> Type {
    if args.is_empty() {
        Type::Custom(path)
    } else {
        Type::Parameterized(path, args.to_vec())
    }
}

/// Whether a parameter is lent for change: written `&mut`.
pub fn lent_for_change(p: &Parameter<'_>) -> bool {
    matches!(p.ownership, OwnershipHint::Mut) || matches!(p.type_, Type::MutableReference(_))
}

/// Does `t` name one of `generics`: what it is depends on the value it is asked of.
fn open(t: &Type, generics: &[String]) -> bool {
    let holes = vec![Type::Infer; generics.len()];
    substitute(t, generics, &holes) != *t
}

struct Module<'m> {
    name: &'m str,
    /// Alias -> its type parameters and target (`type NetResult<T> = Result<T, string>`).
    aliases: HashMap<String, (Vec<String>, Type)>,
}

impl Module<'_> {
    /// A type as this module writes it, with its aliases replaced and every name that is not a core type or a primitive
    /// under the module's own path: a program's type of that name is another one.
    fn see(&self, t: &Type, owner: &str, generics: &[String]) -> Type {
        rename(t, &|n, args| {
            if n == "Self" {
                return Some(Type::Custom(owner.to_string()));
            }
            if let Some((params, target)) = self.aliases.get(n) {
                return Some(self.see(&substitute(target, params, args), owner, generics));
            }
            let known = n.contains("::")
                || generics.iter().any(|g| g == n)
                || crate::type_classification::is_prelude_or_primitive(n)
                || is_core(n);
            (!known).then(|| applied(format!("std::{}::{n}", self.name), args))
        })
    }

    fn callable(&self, f: &FunctionDecl<'_>, owner: &str, generics: &[String]) -> Callable {
        let receiver = f.parameters.iter().find(|p| p.name == "self");
        let names: Vec<String> = generics
            .iter()
            .cloned()
            .chain(f.type_params.iter().map(|t| t.name.clone()))
            .collect();
        Callable {
            changes_receiver: receiver.is_some_and(lent_for_change),
            has_self: receiver.is_some(),
            lends_param: f
                .parameters
                .iter()
                .filter(|p| p.name != "self")
                .map(lent_for_change)
                .collect(),
            ret: f
                .return_type
                .as_ref()
                .filter(|t| !open(t, &names))
                .map(|t| self.see(t, owner, &names)),
        }
    }
}

/// A type `std/rust_core.wji` owns, or a name for one.
fn is_core(name: &str) -> bool {
    surface_type_name(&Type::Parameterized(name.to_string(), Vec::new())).is_some()
}

/// The declarations of a std file as text of its own each: the types it names, its aliases, and every method signature in
/// its `impl` (with an empty body). A declaration is parsed alone, so one the parser does not take (a method named with
/// a keyword) costs no other, and no body is parsed.
#[derive(Default)]
struct Declarations {
    types: Vec<String>,
    aliases: Vec<String>,
    /// The type's name and `impl .. { fn .. {} }`.
    methods: Vec<(String, String)>,
}

fn declarations(text: &str) -> Declarations {
    let tokens = crate::lexer::Lexer::new(text).tokenize_with_locations();
    let mut out = Declarations::default();
    let mut depth = 0usize;
    // the `impl` that is open: its head and type name, and the start of the signature that is read in it
    let mut block: Option<(&str, String)> = None;
    let mut head: Option<usize> = None;
    let mut signature: Option<usize> = None;
    for (i, t) in tokens.iter().enumerate() {
        let name = || match tokens.get(i + 1).map(|n| &n.token) {
            Some(Token::Ident(n)) => Some(n.clone()),
            _ => None,
        };
        match &t.token {
            Token::Struct | Token::Enum if depth == 0 => out.types.extend(name()),
            Token::Type if depth == 0 => out
                .aliases
                .extend(text[t.byte_start..].lines().next().map(str::to_string)),
            Token::Impl if depth == 0 => head = Some(t.byte_start),
            Token::Fn if depth == 1 && block.is_some() => signature = Some(t.byte_start),
            Token::LBrace => {
                if let Some(start) = head.take() {
                    let written = &text[start..t.byte_start];
                    block = implemented(written).map(|ty| (written, ty));
                } else if let (1, Some(start), Some((written, ty))) =
                    (depth, signature.take(), &block)
                {
                    out.methods.push((
                        ty.clone(),
                        format!("{written}{{\n{}{{\n}}\n}}\n", &text[start..t.byte_start]),
                    ));
                }
                depth += 1;
            }
            Token::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    block = None;
                }
            }
            _ => {}
        }
    }
    out
}

fn parsed(text: &str) -> Option<Program<'static>> {
    crate::parser_impl::Parser::new(crate::lexer::Lexer::new(text).tokenize_with_locations())
        .parse()
        .ok()
}

/// The type an `impl` head is for.
fn implemented(head: &str) -> Option<String> {
    match parsed(&format!("{head}{{\n}}\n"))?.items.first()? {
        Item::Impl { block, .. } => Some(type_name_leaf(&block.type_name).to_string()),
        _ => None,
    }
}

/// Read what the files of the std module `name` declare.
fn declared(name: &str, texts: &[String]) -> Types {
    let files: Vec<Declarations> = texts.iter().map(|t| declarations(t)).collect();
    let mut module = Module {
        name,
        aliases: HashMap::new(),
    };
    for program in files
        .iter()
        .flat_map(|f| &f.aliases)
        .filter_map(|a| parsed(a))
    {
        for item in &program.items {
            if let Item::TypeAlias {
                name,
                type_params,
                target,
                ..
            } = item
            {
                module.aliases.insert(
                    name.clone(),
                    (
                        type_params.iter().map(|t| t.name.clone()).collect(),
                        target.clone(),
                    ),
                );
            }
        }
    }
    let own = files.iter().flat_map(|f| &f.types).filter(|n| !is_core(n));
    let mut types: Types = own
        .map(|n| {
            (
                n.clone(),
                StdType {
                    path: format!("std::{name}::{n}"),
                    methods: HashMap::new(),
                },
            )
        })
        .collect();
    for (owner, text) in files.iter().flat_map(|f| &f.methods) {
        let Some(ty) = types.get_mut(owner) else {
            continue;
        };
        for item in parsed(text).iter().flat_map(|p| &p.items) {
            let Item::Impl { block, .. } = item else {
                continue;
            };
            let generics: Vec<String> = block.type_params.iter().map(|t| t.name.clone()).collect();
            for f in &block.functions {
                let c = module.callable(f, &ty.path, &generics);
                ty.methods
                    .entry(f.name.clone())
                    .and_modify(|known| {
                        if known.as_ref() != Some(&c) {
                            *known = None;
                        }
                    })
                    .or_insert(Some(c));
            }
        }
    }
    types
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(files: &[(&str, &str)]) -> StdReceivers {
        StdReceivers::over(files.iter().map(|(p, t)| (p.to_string(), t.to_string())))
    }

    fn std(name: &str) -> Type {
        Type::Custom(format!("std::{name}"))
    }

    #[test]
    fn a_method_is_what_its_receiver_is_declared() {
        let s = over(&[("zip.wj", "pub struct Writer {}\nimpl Writer {\n    pub fn new() -> Writer {\n        Writer {}\n    }\n    pub fn add(&mut self, name: string) -> bool {\n        true\n    }\n    pub fn size(&self) -> int {\n        0\n    }\n    pub fn with(self, n: int) -> Self {\n        self\n    }\n    pub fn fill(&self, out: &mut Vec<u8>, n: int) {\n    }\n}\n")]);
        let w = s.named("std::zip::Writer").expect("declared");
        let of = |m: &str| w.method(m).unwrap_or_else(|| panic!("{m}"));
        assert!(of("add").changes_receiver && of("add").has_self);
        assert!(
            !of("size").changes_receiver
                && !of("with").changes_receiver
                && !of("new").changes_receiver
        );
        assert!(!of("new").has_self);
        assert_eq!(of("new").ret, Some(std("zip::Writer")));
        assert_eq!(
            of("with").ret,
            Some(std("zip::Writer")),
            "`Self` is the type"
        );
        assert_eq!(of("fill").lends_param, [true, false]);
    }

    #[test]
    fn a_result_type_is_named_by_its_module_with_aliases_replaced() {
        let s = over(&[
            ("wire/mod.wj", "pub type Got<T> = Result<T, string>\npub struct End {}\nimpl End {\n    pub fn accept(&self) -> Got<Conn> {\n        Err(\"\")\n    }\n    pub fn read(&self) -> Got<Vec<u8>> {\n        Err(\"\")\n    }\n    pub fn other(&self) -> Option<Elsewhere> {\n        None\n    }\n}\n"),
            ("wire/conn.wj", "pub struct Conn {}\nimpl Conn {\n    pub fn close(&mut self) {\n    }\n}\n"),
        ]);
        let ret = |m: &str| {
            s.named("std::wire::End")
                .and_then(|t| t.method(m))
                .and_then(|c| c.ret.clone())
                .expect("declared")
        };
        assert_eq!(
            ret("accept"),
            Type::Result(Box::new(std("wire::Conn")), Box::new(Type::String))
        );
        assert_eq!(
            ret("read"),
            Type::Result(
                Box::new(Type::Vec(Box::new(Type::Custom("u8".into())))),
                Box::new(Type::String)
            )
        );
        assert_eq!(
            ret("other"),
            Type::Option(Box::new(std("wire::Elsewhere"))),
            "never the bare name, which a program may declare"
        );
        assert!(
            s.named("std::wire::conn::Conn")
                .is_some_and(|t| t.path == "std::wire::Conn"),
            "one name for both spellings"
        );
    }

    #[test]
    fn what_std_does_not_decide_has_no_answer() {
        let s = over(&[
            ("a.wj", "pub struct Box2<T> {}\nimpl<T> Box2<T> {\n    pub fn open(&self) -> Option<T> {\n        None\n    }\n    pub fn map<U>(&self) -> U {\n    }\n}\npub struct HashMap<K, V> {}\nimpl<K, V> HashMap<K, V> {\n    pub fn insert(self, k: K) {\n    }\n}\n"),
            ("b.wj", "pub struct S {}\nimpl S {\n    pub fn put(&mut self) {\n    }\n}\n"),
            ("b/mod.wj", "pub struct S {}\nimpl S {\n    pub fn put(&self) {\n    }\n}\n"),
        ]);
        let b = s.named("std::a::Box2").expect("declared");
        assert_eq!(
            b.method("open").expect("declared").ret,
            None,
            "the value decides `T`"
        );
        assert_eq!(
            b.method("map").expect("declared").ret,
            None,
            "the call decides `U`"
        );
        assert!(
            s.named("std::a::HashMap").is_none(),
            "a core type is the core surface's"
        );
        assert!(
            s.named("std::b::S")
                .expect("declared")
                .method("put")
                .is_none(),
            "two declarations disagree"
        );
        let odd = over(&[("c.wj", "pub struct S {}\nimpl S {\n    pub fn float(self) -> float {\n        0.0\n    }\n    pub fn each<F>(self, f: F)\n    where\n        F: Fn(int) -> int\n    {\n    }\n    pub fn put(&mut self) {\n        if true {\n        }\n    }\n}\n")]);
        let c = odd.named("std::c::S").expect("declared");
        assert!(
            c.method("put").is_some_and(|m| m.changes_receiver),
            "a declaration the parser does not take costs no other"
        );
        assert!(c.method("float").is_none() && c.method("each").is_none());
        assert!(
            s.named("std::nowhere::S").is_none()
                && s.named("app::b::S").is_none()
                && s.named("S").is_none()
        );
    }
}
