//! `std::arena` (ADR-0025): `Arena<T>`, `Handle<T>`, `Scratch` on the interpreter heap.
//!
//! Same observable behavior as `windjammer_runtime::arena` in a debug build: handles are checked on every
//! access (stale handle after `reset()` and foreign handle both panic with the runtime's messages). Scratch
//! values are ordinary heap strings/lists (the Go/JS story); the compile-time escape check
//! (`analyzer::arena_escape`) runs on interpreted programs too, so a program the compiler rejects never runs.

use super::*;
use crate::interpreter::error::Ctl;

/// The values this module builds. A program cannot name them (`std::arena` hands them out).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Arena,
    Handle,
    Scratch,
}

/// A field of one of them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Items,
    Generation,
    Id,
    Index,
    ArenaId,
}

impl Shape {
    fn name(self) -> &'static str {
        match self {
            Shape::Arena => "__Arena",
            Shape::Handle => "__Handle",
            Shape::Scratch => "__Scratch",
        }
    }

    /// Its fields, in the order they are stored.
    fn parts(self) -> &'static [Part] {
        match self {
            Shape::Arena => &[Part::Items, Part::Generation, Part::Id],
            Shape::Handle => &[Part::Index, Part::Generation, Part::ArenaId],
            Shape::Scratch => &[Part::Generation],
        }
    }

    fn of(s: &StructVal) -> Option<Shape> {
        [Shape::Arena, Shape::Handle, Shape::Scratch]
            .into_iter()
            .find(|shape| shape.name() == &*s.name)
    }

    /// Where `part` is stored in `s`.
    fn position(s: &StructVal, part: Part) -> Option<usize> {
        Shape::of(s)?.parts().iter().position(|p| *p == part)
    }

    /// The value with `values` in its fields.
    fn build(self, values: Vec<Value>) -> Value {
        let names = self.parts().iter().map(|p| Rc::from(p.name()));
        Value::Struct(Rc::new(StructVal {
            name: Rc::from(self.name()),
            fields: names.zip(values).collect(),
            copy: self == Shape::Handle,
            uid: 0,
        }))
    }
}

impl Part {
    /// What a debug print of the value calls it.
    fn name(self) -> &'static str {
        match self {
            Part::Items => "items",
            Part::Generation => "generation",
            Part::Id => "id",
            Part::Index => "index",
            Part::ArenaId => "arena_id",
        }
    }
}

fn field(v: &Value, part: Part) -> Value {
    match v {
        Value::Struct(s) => Shape::position(s, part).map_or(Value::Unit, |i| s.fields[i].1.clone()),
        _ => Value::Unit,
    }
}

fn field_mut(v: &mut Value, part: Part) -> Option<&mut Value> {
    let Value::Struct(s) = v else { return None };
    let i = Shape::position(s, part)?;
    Some(&mut Rc::make_mut(s).fields[i].1)
}

fn int(v: &Value) -> i128 {
    match v {
        Value::Int(n, _) => *n,
        _ => -1,
    }
}

fn is(v: &Value, shape: Shape) -> bool {
    matches!(v, Value::Struct(s) if Shape::of(s) == Some(shape))
}

fn items_mut(v: &mut Value) -> &mut Vec<Value> {
    let slot = field_mut(v, Part::Items).expect("checked by caller");
    if !matches!(slot, Value::Vec(_)) {
        *slot = Value::vec(Vec::new());
    }
    match slot {
        // The explicit deref chain selects the slice-backed Vec; clippy's auto-deref suggestion does not compile here.
        #[allow(clippy::explicit_auto_deref)]
        Value::Vec(x) => &mut **Rc::make_mut(x),
        _ => unreachable!(),
    }
}

fn new_arena(it: &mut Interpreter) -> Value {
    it.next_uid += 1;
    Shape::Arena.build(vec![
        Value::vec(Vec::new()),
        Value::typed(0, IntTy::U32),
        Value::typed(it.next_uid as i128, IntTy::U32),
    ])
}

/// Index of `h` in `arena`, after the debug-build checks of the Rust runtime.
fn checked_index(arena: &Value, h: &Value) -> R<usize> {
    if !is(h, Shape::Handle) {
        return Err(semantic(format!(
            "arena access expects a Handle, found {}",
            h.type_name()
        )));
    }
    if int(&field(h, Part::ArenaId)) != int(&field(arena, Part::Id)) {
        return Err(panic_ctl("arena handle used with a different arena"));
    }
    let (hg, ag) = (
        int(&field(h, Part::Generation)),
        int(&field(arena, Part::Generation)),
    );
    if hg != ag {
        return Err(panic_ctl(format!(
            "stale arena handle: allocated before reset (generation {hg}, arena is at generation {ag})"
        )));
    }
    Ok(int(&field(h, Part::Index)) as usize)
}

fn not_arena(method: &str, v: &Value) -> Ctl {
    semantic(format!(
        "no method named `{}` found for value of type `{}`",
        method,
        v.type_name()
    ))
}

pub(super) fn register(r: &mut Registry) {
    for t in ["Arena", "Handle", "Scratch"] {
        r.type_name(t);
    }
    for n in ["Arena::new", "Arena::with_capacity"] {
        r.func(n, |it, _| Ok(new_arena(it)));
    }
    for n in ["Scratch::new", "Scratch::with_capacity"] {
        r.func(n, |_, _| {
            Ok(Shape::Scratch.build(vec![Value::typed(0, IntTy::U32)]))
        });
    }

    r.mutating(Kind::Struct, "alloc", |_, v, a| {
        let x = arg(&a, 0, "alloc")?;
        if is(v, Shape::Scratch) {
            return Ok(x); // GC heap: the value simply lives as long as it is referenced
        }
        if !is(v, Shape::Arena) {
            return Err(not_arena("alloc", v));
        }
        let (generation, id) = (field(v, Part::Generation), field(v, Part::Id));
        let items = items_mut(v);
        items.push(x);
        let index = Value::typed((items.len() - 1) as i128, IntTy::U32);
        Ok(Shape::Handle.build(vec![index, generation, id]))
    });
    r.mutating(Kind::Struct, "reset", |_, v, _| {
        if !(is(v, Shape::Arena) || is(v, Shape::Scratch)) {
            return Err(not_arena("reset", v));
        }
        if is(v, Shape::Arena) {
            items_mut(v).clear();
        }
        let g = int(&field(v, Part::Generation));
        if let Some(generation) = field_mut(v, Part::Generation) {
            *generation = Value::typed((g + 1) % (1 << 32), IntTy::U32);
        }
        Ok(Value::Unit)
    });
    r.pure(Kind::Struct, "get", |_, v, a| {
        if !is(v, Shape::Arena) {
            return Err(not_arena("get", v));
        }
        let h = arg(&a, 0, "get")?;
        let i = checked_index(v, &h)?;
        match field(v, Part::Items) {
            Value::Vec(items) => items
                .get(i)
                .cloned()
                .ok_or_else(|| panic_ctl("arena handle out of bounds")),
            _ => Err(panic_ctl("arena handle out of bounds")),
        }
    });
    r.pure(Kind::Struct, "try_get", |_, v, a| {
        if !is(v, Shape::Arena) {
            return Err(not_arena("try_get", v));
        }
        let h = arg(&a, 0, "try_get")?;
        Ok(match checked_index(v, &h) {
            Ok(i) => match field(v, Part::Items) {
                Value::Vec(items) => items
                    .get(i)
                    .cloned()
                    .map(Value::some)
                    .unwrap_or_else(Value::none),
                _ => Value::none(),
            },
            Err(_) => Value::none(),
        })
    });
    r.place(Kind::Struct, "get_mut", |_, p, a| {
        let v = p.read()?;
        if !is(&v, Shape::Arena) {
            return Err(not_arena("get_mut", &v));
        }
        let h = arg(&a, 0, "get_mut")?;
        let i = checked_index(&v, &h)?;
        Ok(Value::Ref(Box::new(
            p.proj(Proj::Field(Rc::from(Part::Items.name())))
                .proj(Proj::Index(i)),
        )))
    });
    r.place(Kind::Struct, "iter_mut", |_, p, _| {
        let v = p.read()?;
        if !is(&v, Shape::Arena) {
            return Err(not_arena("iter_mut", &v));
        }
        let n = match field(&v, Part::Items) {
            Value::Vec(x) => x.len(),
            _ => 0,
        };
        let items = p.proj(Proj::Field(Rc::from(Part::Items.name())));
        Ok(new_iter(
            (0..n)
                .map(|i| Value::Ref(Box::new(items.proj(Proj::Index(i)))))
                .collect(),
        ))
    });
    r.pure(Kind::Struct, "iter", |_, v, _| {
        if !is(v, Shape::Arena) {
            return Err(not_arena("iter", v));
        }
        Ok(match field(v, Part::Items) {
            Value::Vec(x) => new_iter(x.to_vec()),
            _ => new_iter(Vec::new()),
        })
    });
    r.pure(Kind::Struct, "len", |_, v, _| {
        if !is(v, Shape::Arena) {
            return Err(not_arena("len", v));
        }
        Ok(Value::typed(
            match field(v, Part::Items) {
                Value::Vec(x) => x.len() as i128,
                _ => 0,
            },
            IntTy::I64,
        ))
    });
    r.pure(Kind::Struct, "is_empty", |_, v, _| {
        if !is(v, Shape::Arena) {
            return Err(not_arena("is_empty", v));
        }
        Ok(Value::Bool(
            matches!(field(v, Part::Items), Value::Vec(x) if x.is_empty()),
        ))
    });
    r.pure(Kind::Struct, "generation", |_, v, _| {
        if !(is(v, Shape::Arena) || is(v, Shape::Scratch)) {
            return Err(not_arena("generation", v));
        }
        Ok(Value::typed(int(&field(v, Part::Generation)), IntTy::I64))
    });
    r.pure(Kind::Struct, "index", |_, v, _| {
        if !is(v, Shape::Handle) {
            return Err(not_arena("index", v));
        }
        Ok(Value::typed(int(&field(v, Part::Index)), IntTy::I64))
    });
    r.pure(Kind::Struct, "str", |_, v, a| {
        if !is(v, Shape::Scratch) {
            return Err(not_arena("str", v));
        }
        Ok(Value::str(arg_str(&a, 0, "str")?.to_string()))
    });
    r.pure(Kind::Struct, "new_string", |_, v, _| {
        if !is(v, Shape::Scratch) {
            return Err(not_arena("new_string", v));
        }
        Ok(Value::str(String::new()))
    });
    r.pure(Kind::Struct, "new_list", |_, v, _| {
        if !is(v, Shape::Scratch) {
            return Err(not_arena("new_list", v));
        }
        Ok(Value::vec(Vec::new()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle works in the arena that made it, until that arena is reset; the errors say which of the two went wrong.
    #[test]
    fn a_handle_belongs_to_its_arena_and_generation() {
        let it = &mut Interpreter::new();
        let (first, second) = (new_arena(it), new_arena(it));
        let part = |part| field(&first, part);
        let handle = |generation| {
            Shape::Handle.build(vec![
                Value::typed(3, IntTy::U32),
                generation,
                part(Part::Id),
            ])
        };
        let h = handle(part(Part::Generation));
        let error = |arena: &Value, h: &Value| match checked_index(arena, h) {
            Err(e) => format!("{e:?}"),
            Ok(i) => panic!("index {i}"),
        };
        assert!(matches!(checked_index(&first, &h), Ok(3)));
        assert!(error(&second, &h).contains("used with a different arena"));
        let old = handle(Value::typed(7, IntTy::U32));
        assert!(error(&first, &old).contains("generation 7, arena is at generation 0"));
        assert!(error(&first, &second).contains("expects a Handle"));
    }
}
