//! Pattern matching with optional by-reference bindings (`&mut` scrutinees).

use super::engine::{Import, Interpreter};
use super::value::*;
use crate::parser::{EnumPatternBinding, Literal, Pattern};
use std::rc::Rc;

type Binds = Vec<(&'static str, Value)>;

impl Interpreter {
    /// Does `name` (as written in a pattern) denote this enum value's variant?
    fn variant_matches(&self, name: &str, e: &EnumVal) -> bool {
        // the common spelling: a bare variant name (`Some(v)`, `None`)
        if !name.bytes().any(|c| c == b'.' || c == b':') {
            return &*e.variant == name;
        }
        let normalized = name.replace('.', "::");
        let name = normalized.as_str();
        let (en, var) = match name.rsplit_once("::") {
            Some((en, v)) => (Some(en.rsplit("::").next().unwrap_or(en)), v),
            None => (None, name),
        };
        if &*e.variant != var {
            return false;
        }
        // a crate enum's value names its crate (`demo::Kind`): the pattern may write `Kind::A` (imported) or the full path
        if e.ty.contains("::") {
            let written = name.rsplit_once("::").map(|(head, _)| head).unwrap_or("");
            return written == &*e.ty
                || e.ty
                    .strip_suffix(written)
                    .is_some_and(|q| q.ends_with("::"));
        }
        match en {
            Some("Self") | None => true,
            Some(_) if !self.dup_types.is_empty() => {
                let written = name.rsplit_once("::").map(|(head, _)| head).unwrap_or("");
                self.written_type_is(written, &e.ty)
            }
            Some(t) => {
                *e.ty == *t
                    || self
                        .type_aliases
                        .get(t)
                        .map(|a| matches!(a, crate::parser::Type::Custom(n) if **n == *e.ty))
                        .unwrap_or(false)
            }
        }
    }

    fn literal_matches(&self, l: &Literal, v: &Value) -> bool {
        let lv = self.literal(l);
        match (&lv, v) {
            (Value::Int(a, _), Value::Int(b, _)) => a == b,
            (Value::Float(a, _), Value::Float(b, _)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Char(a), Value::Char(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            _ => false,
        }
    }

    /// Order of `v` relative to the literal bound `l` (`Some(Less)` means `v < l`), if comparable.
    fn literal_order(&self, l: &Literal, v: &Value) -> Option<std::cmp::Ordering> {
        match (&self.literal(l), v) {
            (Value::Int(a, _), Value::Int(b, _)) => Some(b.cmp(a)),
            (Value::Float(a, _), Value::Float(b, _)) => b.partial_cmp(a),
            (Value::Char(a), Value::Char(b)) => Some(b.cmp(a)),
            _ => None,
        }
    }

    /// Match `pat` against `v`. `place` is the location of `v` (when known) so that
    /// `by_ref` bindings can alias the matched parts.
    pub(crate) fn match_pattern(
        &mut self,
        pat: &'static Pattern<'static>,
        v: &Value,
        place: Option<&Place>,
        by_ref: bool,
        binds: &mut Binds,
    ) -> bool {
        let v = match v {
            Value::Ref(p) => match p.read() {
                Ok(inner) => {
                    return self.match_pattern(pat, &inner, Some(p), true, binds);
                }
                Err(_) => return false,
            },
            other => other,
        };
        let bind_val = |name: &'static str, binds: &mut Binds, v: &Value, place: Option<&Place>, by_ref: bool| {
            match (by_ref, place) {
                (true, Some(p)) if !matches!(v, Value::Unit) => binds.push((name, Value::Ref(Box::new(p.clone())))),
                _ => binds.push((name, v.clone())),
            }
        };
        match pat {
            Pattern::Wildcard => true,
            Pattern::Identifier(name) | Pattern::MutBinding(name) | Pattern::Ref(name) => {
                // A name declared `const` (here, imported, or by path) is compared by value, never bound.
                // Only the declaration decides; capitalization plays no part. The const in scope is asked
                // first: an unrelated enum's variant of the same name does not shadow it.
                if matches!(pat, Pattern::Identifier(_)) {
                    if let Some(eq) = self.const_pattern_eq(name, v) {
                        return eq;
                    }
                }
                // A bare identifier that names a unit enum variant is a value pattern.
                // (a variant name never binds: a non-matching value must fail the pattern)
                if name == "None" || self.is_known_variant_name(name) {
                    return match v {
                        Value::Enum(e) => matches!(e.payload, Payload::Unit) && &*e.variant == name.as_str(),
                        _ => false,
                    };
                }
                bind_val(name.as_str(), binds, v, place, by_ref);
                true
            }
            Pattern::RefMut(name) => {
                match place {
                    Some(p) => binds.push((name.as_str(), Value::Ref(Box::new(p.clone())))),
                    None => binds.push((name.as_str(), v.clone())),
                }
                true
            }
            Pattern::Reference(inner) => self.match_pattern(inner, v, place, by_ref, binds),
            Pattern::Literal(l) => self.literal_matches(l, v),
            Pattern::Range { start, end, inclusive } => {
                use std::cmp::Ordering::*;
                let above = match start {
                    Some(l) => matches!(self.literal_order(l, v), Some(Greater | Equal)),
                    None => true,
                };
                let below = match end {
                    Some(l) => match self.literal_order(l, v) {
                        Some(Less) => true,
                        Some(Equal) => *inclusive,
                        _ => false,
                    },
                    None => true,
                };
                above && below
            }
            Pattern::Or(alts) => {
                for a in alts {
                    let mark = binds.len();
                    if self.match_pattern(a, v, place, by_ref, binds) {
                        return true;
                    }
                    binds.truncate(mark);
                }
                false
            }
            Pattern::Tuple(pats) => match v {
                Value::Tuple(items) if items.len() == pats.len() => {
                    for (i, (p, x)) in pats.iter().zip(items.iter()).enumerate() {
                        let sub = place.map(|pl| pl.proj(Proj::Index(i)));
                        if !self.match_pattern(p, x, sub.as_ref(), by_ref, binds) {
                            return false;
                        }
                    }
                    true
                }
                Value::Unit => pats.is_empty(),
                _ => false,
            },
            Pattern::EnumVariant(name, binding) => {
                if self.match_variant(name, binding, v, place, by_ref, binds) {
                    return true;
                }
                // A path with no payload parses as a unit variant; one that names a `const`
                // (`crate::m::NAME`, `m::NAME`) is compared by value. Only a failed variant test asks.
                matches!(binding, EnumPatternBinding::None)
                    && self.const_pattern_eq(name, v) == Some(true)
            }
        }
    }

    /// If `name` (as written in a pattern) is declared `const`, whether `v` equals that const's value.
    /// `None`: not a const, so the pattern binds. A const whose value cannot be evaluated matches nothing.
    fn const_pattern_eq(&mut self, name: &str, v: &Value) -> Option<bool> {
        let (m, n) = self.pattern_const(self.scope.module, name)?;
        // An enum value whose enum declares a variant of this name, tested against a const of another
        // type: the name is that variant, not the unrelated const, so the variant pattern decides.
        if let Value::Enum(e) = super::place::deref_value(v.clone()).as_ref().unwrap_or(v) {
            let declares = self
                .enums
                .get(&*e.ty)
                .is_some_and(|d| d.variants.iter().any(|x| x.name == name));
            if declares {
                let same_enum = self
                    .global_value(m, &n)
                    .ok()
                    .and_then(|w| super::place::deref_value(w).ok())
                    .is_some_and(|w| matches!(&w, Value::Enum(c) if c.ty == e.ty));
                if !same_enum {
                    return None;
                }
            }
        }
        let Some(want) = self
            .global_value(m, &n)
            .ok()
            .and_then(|w| super::place::deref_value(w).ok())
        else {
            return Some(false);
        };
        let got = super::place::deref_value(v.clone()).unwrap_or_else(|_| v.clone());
        Some(want.structural_eq(&got))
    }

    /// The `const` a pattern name denotes, as (declaring module, name): a const of `module`, one it
    /// imports (`use m::NAME`, a glob), or one named by a path (`crate::m::NAME`, `m::NAME`, `super::NAME`).
    pub(crate) fn pattern_const(&self, module: usize, name: &str) -> Option<(usize, String)> {
        if !name.contains("::") {
            // the common case, every binding name of every pattern: no path to split
            return self.const_path(module, &[name], 0);
        }
        let segs: Vec<&str> = name.split("::").collect();
        self.const_path(module, &segs, 0)
    }

    fn const_path(&self, module: usize, segs: &[&str], depth: usize) -> Option<(usize, String)> {
        if depth > 16 || segs.is_empty() {
            return None;
        }
        let mut module = module;
        let mut segs = segs;
        while segs.len() > 1 && matches!(segs[0], "crate" | "self" | "super") {
            module = match segs[0] {
                "crate" => self.crate_root_module(module),
                "super" => self.modules[module].parent.unwrap_or(0),
                _ => module,
            };
            segs = &segs[1..];
        }
        let first = segs[0];
        let tail = &segs[1..];
        // the module and its function-body `use` overlays, innermost first
        let chain = || {
            let mut m = Some(module);
            std::iter::from_fn(move || {
                let cur = m?;
                m = self.modules[cur].fallback;
                Some(cur)
            })
        };
        if tail.is_empty() {
            if let Some(m) = chain().find(|m| self.modules[*m].const_values.contains(first)) {
                return Some((m, first.to_string()));
            }
            return match chain().find_map(|m| self.modules[m].imports.get(first)) {
                Some(Import::Item(im, n)) => {
                    let parts: Vec<&str> = n.split("::").collect();
                    self.const_path(*im, &parts, depth + 1)
                }
                Some(Import::Both(_, im, n)) => self.const_path(*im, &[n.as_str()], depth + 1),
                _ => None,
            };
        }
        if let Some(&child) = self.modules[module].children.get(first) {
            return self.const_path(child, tail, depth + 1);
        }
        match chain().find_map(|m| self.modules[m].imports.get(first)) {
            Some(Import::Module(m)) => self.const_path(*m, tail, depth + 1),
            Some(Import::Both(m, _, _)) => self.const_path(*m, tail, depth + 1),
            Some(Import::Item(im, n)) => {
                let mut parts: Vec<&str> = n.split("::").collect();
                parts.extend_from_slice(tail);
                self.const_path(*im, &parts, depth + 1)
            }
            _ => None,
        }
    }

    /// Is `name` declared `const` in any module? (A conservative refusal for the JIT, which has no module.)
    pub(crate) fn any_const_named(&self, name: &str) -> bool {
        self.modules.iter().any(|m| m.const_values.contains(name))
    }

    pub(crate) fn is_known_variant_name(&self, name: &str) -> bool {
        self.enums.values().any(|d| d.variants.iter().any(|v| v.name == name))
            && !self.structs.contains_key(name)
    }

    fn match_variant(
        &mut self,
        name: &'static str,
        binding: &'static EnumPatternBinding<'static>,
        v: &Value,
        place: Option<&Place>,
        by_ref: bool,
        binds: &mut Binds,
    ) -> bool {
        // struct / tuple-struct destructuring
        if let Value::Struct(s) = v {
            let sn = name.rsplit("::").next().unwrap_or(name);
            let sn = if sn == "Self" { self.scope.self_ty.as_deref().unwrap_or(sn) } else { sn };
            let same = if self.dup_types.is_empty() || sn == "Self" { &*s.name == sn } else { self.written_type_is(name, &s.name) };
            if !same {
                return false;
            }
            return match binding {
                EnumPatternBinding::None | EnumPatternBinding::Wildcard => true,
                EnumPatternBinding::Single(b) => {
                    if let Some((_, fv)) = s.fields.first() {
                        if let Some(eq) = self.const_pattern_eq(b, fv) {
                            return eq;
                        }
                        let sub = place.map(|p| p.proj(Proj::Field(s.fields[0].0.clone())));
                        match (by_ref, &sub) {
                            (true, Some(sp)) => binds.push((b.as_str(), Value::Ref(Box::new(sp.clone())))),
                            _ => binds.push((b.as_str(), fv.clone())),
                        }
                        true
                    } else {
                        false
                    }
                }
                EnumPatternBinding::Tuple(ps) => {
                    for (i, p) in ps.iter().enumerate() {
                        let Some((fname, fv)) = s.fields.get(i) else { return false };
                        let sub = place.map(|pl| pl.proj(Proj::Field(fname.clone())));
                        if !self.match_pattern(p, fv, sub.as_ref(), by_ref, binds) {
                            return false;
                        }
                    }
                    true
                }
                EnumPatternBinding::Struct(fps, _) => {
                    for (fname, p) in fps {
                        let Some((n, fv)) = s.fields.iter().find(|(n, _)| &**n == fname.as_str()) else { return false };
                        let sub = place.map(|pl| pl.proj(Proj::Field(n.clone())));
                        if !self.match_pattern(p, fv, sub.as_ref(), by_ref, binds) {
                            return false;
                        }
                    }
                    true
                }
            };
        }
        let Value::Enum(e) = v else { return false };
        let e: Rc<EnumVal> = e.clone();
        if !self.variant_matches(name, &e) {
            return false;
        }
        match (binding, &e.payload) {
            (EnumPatternBinding::None, _) | (EnumPatternBinding::Wildcard, _) => true,
            (EnumPatternBinding::Single(b), Payload::Tuple(vs)) => {
                if vs.len() != 1 {
                    // Single binding to a multi-field variant binds nothing sensible
                    return false;
                }
                if let Some(eq) = self.const_pattern_eq(b, &vs[0]) {
                    return eq;
                }
                let sub = place.map(|p| p.proj(Proj::Index(0)));
                match (by_ref, &sub) {
                    (true, Some(sp)) => binds.push((b.as_str(), Value::Ref(Box::new(sp.clone())))),
                    _ => binds.push((b.as_str(), vs[0].clone())),
                }
                true
            }
            (EnumPatternBinding::Tuple(ps), Payload::Tuple(vs)) => {
                if ps.len() != vs.len() {
                    return false;
                }
                for (i, (p, x)) in ps.iter().zip(vs.iter()).enumerate() {
                    let sub = place.map(|pl| pl.proj(Proj::Index(i)));
                    if !self.match_pattern(p, x, sub.as_ref(), by_ref, binds) {
                        return false;
                    }
                }
                true
            }
            (EnumPatternBinding::Struct(fps, _), Payload::Struct(fs)) => {
                for (fname, p) in fps {
                    let Some((n, fv)) = fs.iter().find(|(n, _)| &**n == fname.as_str()) else { return false };
                    let sub = place.map(|pl| pl.proj(Proj::Field(n.clone())));
                    if !self.match_pattern(p, fv, sub.as_ref(), by_ref, binds) {
                        return false;
                    }
                }
                true
            }
            _ => false,
        }
    }
}
