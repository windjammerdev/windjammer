//! The body of a `Value::Vec`: a `Vec<Value>`, or, for a vector whose elements are all scalars of one
//! type (`bool`, an integer width that fits `i64`, `f64`), the scalars packed (1 or 8 bytes each instead
//! of a 32-byte `Value`).
//!
//! Every reader that wants `&[Value]` gets one (`Deref`): a packed body unpacks into a cache the first
//! time and keeps it until the next write; every writer that wants `&mut Vec<Value>` (`DerefMut`) unpacks
//! the body for good. The hot paths (`len`, element reads and stores, `push`, the machine-code loop
//! helpers) work on the packed form directly through the inherent methods below, so a packed vector
//! answers every question exactly as the unpacked one does.
//!
//! **The write chokepoint.** The storage is private: every mutable access goes through a method of this module
//! (`DerefMut`, `set_value`, `push_value`, and the raw doors `packed_mut` / `values_mut` that machine code takes pointers
//! from), and each of them bumps the body's write generation `gen` once. A device mirror of a body (the GPU residency
//! design) is current while `(body_id, gen)` is unchanged. A raw door bumps when the pointer is handed out: the body is
//! uniquely owned while the pointer is live, so no launch reads it in between.
//! `tests/vecbody_chokepoint_test.rs` fails if code outside this module names the storage.
//!
//! **Identity.** `body_id` is 0 until something asks for it (`body_id(&ids)`), then the next value of the caller's
//! [`BodyIds`], never reused. The id source belongs to the session that keys mirrors by it (one per interpreter, next
//! to its mirror table), not to the process: a body is `Rc`-shared and not `Send`, so it never leaves the interpreter
//! that made it. A clone (what `Rc::make_mut` makes of a shared body) is a new value and starts at 0 again, so it can
//! never be mistaken for its source. Addresses are never identities (a freed `Rc` address is reused).
//!
//! **Drops.** A numbered body holds its source's drop queue; dropping it queues its id there
//! (`BodyIds::take_dropped`), so the session can free the device mirror. A body that a second source numbers takes a
//! fresh id from it and is reported dropped to the first, so ids from two sources never meet in one table.

use super::int::IntTy;
use super::rowpack::{RowCell, RowLayout, RowPack};
use super::value::{FloatTy, Proj, Value};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub enum Packed {
    Bool(Vec<bool>),
    /// Values of width `t` (a width whose values fit `i64`: not `u64`/`usize`/`i128`/`u128`).
    Int(Vec<i64>, IntTy),
    Float(Vec<f64>, FloatTy),
    /// `u8` elements, one byte each (a 2048x2048 RGBA map is 16 MB, not 128 MB of `i64`). Built by the crate-host wire
    /// decoder; every element reads back as `Value::Int(x, U8)`.
    Bytes(Vec<u8>),
    /// `f32` elements, four bytes each, bit-exact (NaN payloads and signs survive). Built by the wire decoder and
    /// `to_f32s`; every element reads back as `Value::Float(carrier, F32)`.
    F32(Vec<f32>),
    /// Structs of one declared layout, one flat row each (`rowpack.rs`). Built from an unpacked body by the first machine
    /// code that works on its fields (`VecBody::pack_rows`).
    Rows(RowPack),
}

/// The storage of a body (private: only this module's methods reach it, so every write passes the chokepoint).
#[derive(Clone, Debug)]
enum Repr {
    Values(Vec<Value>),
    Packed(Packed, OnceCell<Vec<Value>>),
}

/// A vector body: its storage, its identity for device mirrors and its write generation (see the module docs).
pub struct VecBody {
    repr: Repr,
    /// 0 until `body_id(&ids)` assigns one; never copied by `Clone`.
    id: Cell<u64>,
    /// The drop queue of the source that assigned `id` (`None` while `id` is 0); never copied by `Clone`.
    source: RefCell<Option<DropQueue>>,
    /// Bumped once by every mutable access (the chokepoint methods below).
    gen: u64,
    /// How often this body, packed as rows, was unpacked as a whole and written after that (`MAX_UNPACKED`).
    unpacked: u8,
}

/// A body unpacked this often between writes is not packed as rows again: a program that keeps asking for the whole
/// vector pays for both forms every time around, and is faster on the unpacked one.
const MAX_UNPACKED: u8 = 4;

/// The ids of a source's bodies that were dropped, until the session takes them: shared by the source and every
/// body it numbered (bodies are `Rc`-shared and not `Send`, so the queue never crosses threads).
type DropQueue = Rc<RefCell<Vec<u64>>>;

/// The source of `body_id`s for one session (the owner of a mirror table keyed by them): starts at 1, never reuses
/// a value, and collects the ids of its bodies as they are dropped. Ids from two sources are unrelated, so a table
/// only ever asks its own.
#[derive(Debug)]
pub struct BodyIds {
    next: Cell<u64>,
    dropped: DropQueue,
}

impl BodyIds {
    pub fn new() -> BodyIds {
        BodyIds {
            next: Cell::new(1),
            dropped: Rc::new(RefCell::new(Vec::new())),
        }
    }

    fn take(&self) -> u64 {
        let id = self.next.get();
        self.next.set(id + 1);
        id
    }

    /// The ids of this source's bodies dropped (or renumbered by another source) since the last call.
    pub(crate) fn take_dropped(&self) -> Vec<u64> {
        std::mem::take(&mut *self.dropped.borrow_mut())
    }
}

impl Default for BodyIds {
    fn default() -> BodyIds {
        BodyIds::new()
    }
}

impl Drop for VecBody {
    fn drop(&mut self) {
        if let Some(q) = self.source.get_mut().take() {
            q.borrow_mut().push(self.id.get());
        }
    }
}

impl Clone for VecBody {
    /// A copy is a new value: a fresh (unassigned) id, never the source's.
    fn clone(&self) -> VecBody {
        VecBody::of(self.repr.clone())
    }
}

impl std::fmt::Debug for VecBody {
    /// The storage only (identity and generation are bookkeeping, not part of the value).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.repr.fmt(f)
    }
}

/// The element type a `Vec<..>` parameter asks for, when `VecBody::retagged` serves it: `f64` and the integer widths
/// (not `f32`: it rounds, so it keeps the generic coercion).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retag {
    F64,
    Int(IntTy),
}

/// The `f32` a carrier holds, bit for bit (a NaN keeps its sign and payload; see `value::carrier_to_f32_bits`).
pub fn carrier_f32(f: f64) -> f32 {
    f32::from_bits(super::value::carrier_to_f32_bits(f))
}

/// The carrier of an `f32`, bit for bit.
pub fn f32_carrier(x: f32) -> f64 {
    super::value::f32_bits_to_carrier(x.to_bits())
}

fn int_packable(t: IntTy) -> bool {
    !matches!(t, IntTy::U64 | IntTy::Usize | IntTy::I128 | IntTy::U128)
}

impl Packed {
    fn len(&self) -> usize {
        match self {
            Packed::Bool(v) => v.len(),
            Packed::Int(v, _) => v.len(),
            Packed::Float(v, _) => v.len(),
            Packed::Bytes(v) => v.len(),
            Packed::F32(v) => v.len(),
            Packed::Rows(r) => r.len(),
        }
    }

    fn get(&self, i: usize) -> Option<Value> {
        Some(match self {
            Packed::Bool(v) => Value::Bool(*v.get(i)?),
            Packed::Int(v, t) => Value::Int(*v.get(i)? as i128, *t),
            Packed::Float(v, t) => Value::Float(*v.get(i)?, *t),
            Packed::Bytes(v) => Value::Int(*v.get(i)? as i128, IntTy::U8),
            Packed::F32(v) => Value::Float(f32_carrier(*v.get(i)?), FloatTy::F32),
            Packed::Rows(r) => return r.get(i),
        })
    }

    fn unpack(&self) -> Vec<Value> {
        match self {
            Packed::Bool(v) => v.iter().map(|b| Value::Bool(*b)).collect(),
            Packed::Int(v, t) => v.iter().map(|x| Value::Int(*x as i128, *t)).collect(),
            Packed::Float(v, t) => v.iter().map(|x| Value::Float(*x, *t)).collect(),
            Packed::Bytes(v) => v
                .iter()
                .map(|x| Value::Int(*x as i128, IntTy::U8))
                .collect(),
            Packed::F32(v) => v
                .iter()
                .map(|x| Value::Float(f32_carrier(*x), FloatTy::F32))
                .collect(),
            Packed::Rows(r) => r.unpack(),
        }
    }

    /// An empty packing for `x`'s type, if it has one.
    fn for_value(x: &Value) -> Option<Packed> {
        Some(match x {
            Value::Bool(_) => Packed::Bool(Vec::new()),
            Value::Int(i, t) if int_packable(*t) && i64::try_from(*i).is_ok() => Packed::Int(Vec::new(), *t),
            Value::Float(_, t) => Packed::Float(Vec::new(), *t),
            _ => return None,
        })
    }

    /// Store `x` at `i` (or append it when `i == len`) if it has this packing's exact type.
    fn put(&mut self, i: usize, x: &Value) -> bool {
        fn at<T>(v: &mut Vec<T>, i: usize, x: T) -> bool {
            if i < v.len() {
                v[i] = x;
            } else {
                v.push(x);
            }
            true
        }
        match (self, x) {
            (Packed::Bool(v), Value::Bool(b)) => at(v, i, *b),
            (Packed::Int(v, t), Value::Int(n, u)) if t == u => match i64::try_from(*n) {
                Ok(n) => at(v, i, n),
                Err(_) => false,
            },
            // an untyped float literal stored into an `f64` packing is an `f64` element (vecretag.md, item 6)
            (Packed::Float(v, t), Value::Float(f, u)) if t == u || (*t == FloatTy::F64 && *u == FloatTy::Lit) => at(v, i, *f),
            (Packed::Bytes(v), Value::Int(n, IntTy::U8)) => match u8::try_from(*n) {
                Ok(n) => at(v, i, n),
                Err(_) => false,
            },
            (Packed::F32(v), Value::Float(f, FloatTy::F32)) => at(v, i, carrier_f32(*f)),
            (Packed::Rows(r), x) => r.put(i, x),
            _ => false,
        }
    }
}

impl Default for VecBody {
    fn default() -> VecBody {
        VecBody::of(Repr::Values(Vec::new()))
    }
}

impl From<Vec<Value>> for VecBody {
    fn from(v: Vec<Value>) -> VecBody {
        VecBody::of(Repr::Values(v))
    }
}

impl std::ops::Deref for VecBody {
    type Target = Vec<Value>;
    fn deref(&self) -> &Vec<Value> {
        match &self.repr {
            Repr::Values(v) => v,
            Repr::Packed(p, cache) => cache.get_or_init(|| p.unpack()),
        }
    }
}

impl std::ops::DerefMut for VecBody {
    /// A chokepoint door: unpacks for good and bumps `gen`.
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        self.bump();
        self.unpack_in_place()
    }
}

impl VecBody {
    fn of(repr: Repr) -> VecBody {
        VecBody {
            repr,
            id: Cell::new(0),
            source: RefCell::new(None),
            gen: 0,
            unpacked: 0,
        }
    }

    /// The one place `gen` moves.
    fn bump(&mut self) {
        self.gen = self.gen.wrapping_add(1);
    }

    /// The storage as `Vec<Value>`, unpacking a packed body for good (no bump: the callers bump).
    fn unpack_in_place(&mut self) -> &mut Vec<Value> {
        if let Repr::Packed(p, cache) = &mut self.repr {
            if matches!(p, Packed::Rows(_)) {
                self.unpacked = self.unpacked.saturating_add(1);
            }
            let vals = cache.take().unwrap_or_else(|| p.unpack());
            self.repr = Repr::Values(vals);
        }
        match &mut self.repr {
            Repr::Values(v) => v,
            Repr::Packed(..) => unreachable!("unpacked above"),
        }
    }

    /// A body that holds `p` (no `Value` is built until something asks for the unpacked view).
    pub fn from_packed(p: Packed) -> VecBody {
        VecBody::of(Repr::Packed(p, OnceCell::new()))
    }

    /// This body's identity for device mirrors: assigned from `ids` (the session's source) on first request, then
    /// fixed for the life of the body (a clone gets its own). Asked by another source, the body takes a fresh id from
    /// it and its old id is reported dropped to the old source, so no table ever holds an id another source made.
    pub fn body_id(&self, ids: &BodyIds) -> u64 {
        let mut source = self.source.borrow_mut();
        if !source.as_ref().is_some_and(|q| Rc::ptr_eq(q, &ids.dropped)) {
            if let Some(old) = source.take() {
                old.borrow_mut().push(self.id.get());
            }
            self.id.set(ids.take());
            *source = Some(Rc::clone(&ids.dropped));
        }
        self.id.get()
    }

    /// The write generation: changes on every mutable access (a mirror recorded at another `gen` is stale).
    pub fn gen(&self) -> u64 {
        self.gen
    }

    /// The number of elements (no unpacking).
    pub fn len(&self) -> usize {
        match &self.repr {
            Repr::Values(v) => v.len(),
            Repr::Packed(p, _) => p.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Element `i`, by value (no unpacking).
    pub fn get_value(&self, i: usize) -> Option<Value> {
        match &self.repr {
            Repr::Values(v) => v.get(i).map(Value::dup),
            // whole elements of packed rows are built one by one only while that is cheaper than the unpacked form
            Repr::Packed(Packed::Rows(r), cache) => match cache.get() {
                Some(v) => v.get(i).map(Value::dup),
                None if r.note_built() => cache.get_or_init(|| r.unpack()).get(i).map(Value::dup),
                None => r.get(i),
            },
            Repr::Packed(p, _) => p.get(i),
        }
    }

    /// The same elements with every untyped literal tagged as the element type `to` of the `Vec<..>` parameter the
    /// vector is about to be coerced to (same values, new tags), as a NEW body. `None`: no element is an untyped
    /// literal of that family, a non-scalar or another width is present, or an integer literal does not fit `to`
    /// (the generic coercion then runs, and raises its range error). See `docs/design/interp-soundness/vecretag.md`.
    /// `first_is(coerce::needs_coerce)` without building the first element of a packed body: a packed body's elements
    /// all carry its width, so its first needs a coercion exactly when the width is the untyped literal's.
    pub fn first_needs_coerce(&self) -> bool {
        match &self.repr {
            Repr::Packed(Packed::Int(v, t), _) => *t == IntTy::Lit && !v.is_empty(),
            Repr::Packed(Packed::Float(v, t), _) => *t == FloatTy::Lit && !v.is_empty(),
            Repr::Packed(
                Packed::Bool(_) | Packed::Bytes(_) | Packed::F32(_) | Packed::Rows(_),
                _,
            ) => false,
            Repr::Values(v) => v.first().is_some_and(super::coerce::needs_coerce),
        }
    }

    pub fn retagged(&self, to: Retag) -> Option<VecBody> {
        match (&self.repr, to) {
            (Repr::Packed(Packed::Float(v, FloatTy::Lit), _), Retag::F64) => {
                Some(VecBody::from_packed(Packed::Float(v.clone(), FloatTy::F64)))
            }
            (Repr::Packed(Packed::Int(v, IntTy::Lit), _), Retag::Int(t)) => {
                if !v.iter().all(|x| t.fits(*x as i128)) {
                    return None;
                }
                Some(if int_packable(t) {
                    VecBody::from_packed(Packed::Int(v.clone(), t))
                } else {
                    VecBody::from(v.iter().map(|x| Value::Int(*x as i128, t)).collect::<Vec<_>>())
                })
            }
            (Repr::Values(v), Retag::F64) if matches!(v.first(), Some(Value::Float(_, FloatTy::Lit))) => {
                let mut out = Vec::with_capacity(v.len());
                for x in v {
                    match x {
                        Value::Float(f, FloatTy::Lit | FloatTy::F64) => out.push(Value::Float(*f, FloatTy::F64)),
                        _ => return None,
                    }
                }
                Some(VecBody::from(out))
            }
            (Repr::Values(v), Retag::Int(t)) if matches!(v.first(), Some(Value::Int(_, IntTy::Lit))) => {
                let mut out = Vec::with_capacity(v.len());
                for x in v {
                    match x {
                        Value::Int(n, IntTy::Lit) if t.fits(*n) => out.push(Value::Int(*n, t)),
                        Value::Int(n, u) if *u == t => out.push(Value::Int(*n, t)),
                        _ => return None,
                    }
                }
                Some(VecBody::from(out))
            }
            _ => None,
        }
    }

    /// Whether `f` holds of the first element, WITHOUT materializing a packed body's `Vec<Value>` cache (a `first()`
    /// through `Deref` unpacks the whole body, O(n), again after every push that clears the cache).
    pub fn first_is(&self, f: impl Fn(&Value) -> bool) -> bool {
        match &self.repr {
            Repr::Packed(p, _) => p.get(0).is_some_and(|x| f(&x)),
            Repr::Values(v) => v.first().is_some_and(f),
        }
    }

    /// Whether the unpacked `Vec<Value>` view has been materialized (a packed body only).
    #[cfg(test)]
    pub fn unpacked_cache_built(&self) -> bool {
        matches!(&self.repr, Repr::Packed(_, c) if c.get().is_some())
    }

    /// The packed scalars, if the body is packed.
    pub fn packed(&self) -> Option<&Packed> {
        match &self.repr {
            Repr::Packed(p, _) => Some(p),
            Repr::Values(_) => None,
        }
    }

    /// Whether a body packed as rows has been unpacked as a whole for a reader. A write then makes that the storage: to
    /// write the rows and drop the view would have the next such reader unpack every element again. (Machine code packs
    /// it again within its budget, `resolved/jit/rows.rs`.)
    pub(crate) fn rows_unpacked(&self) -> bool {
        matches!(&self.repr, Repr::Packed(Packed::Rows(_), cache) if cache.get().is_some())
    }

    /// The rows of a body packed as struct rows.
    pub fn rows(&self) -> Option<&RowPack> {
        match &self.repr {
            Repr::Packed(Packed::Rows(r), _) => Some(r),
            _ => None,
        }
    }

    /// Whether the body is packed as rows of `layout`.
    pub(crate) fn has_rows(&self, layout: &Rc<RowLayout>) -> bool {
        self.rows()
            .is_some_and(|r| Rc::ptr_eq(r.layout(), layout) || **r.layout() == **layout)
    }

    /// Hold this body's structs as rows of `layout`, when every element is one (`rowpack.rs`). Whether it does now. No
    /// element changes: every reader sees the values it saw.
    ///
    /// Rows that are there stay where they are: a loop that has the vector under two names builds a view for each, and
    /// the second call must not free what the first view points into. Over the limit (`MAX_UNPACKED`) it only says no,
    /// and the interpreter's write that follows, whose helpers drop every view, makes the unpacked form the storage.
    pub fn pack_rows(&mut self, layout: &Rc<RowLayout>) -> bool {
        let over = self.unpacked >= MAX_UNPACKED;
        match &self.repr {
            Repr::Packed(Packed::Rows(_), cache) => {
                self.has_rows(layout) && !(over && cache.get().is_some())
            }
            Repr::Values(v) if !v.is_empty() && !over => {
                let Some(r) = RowPack::pack(v, layout) else {
                    return false;
                };
                self.bump();
                self.repr = Repr::Packed(Packed::Rows(r), OnceCell::new());
                true
            }
            _ => false,
        }
    }

    /// A chokepoint door for raw readers and writers: the address of row 0 of a body packed as rows, and the number of
    /// rows. `write`: the caller may store through it, so `gen` moves and the unpacked cache goes, as in `packed_mut`.
    pub fn rows_ptr(&mut self, write: bool) -> Option<(*mut u64, usize)> {
        self.rows()?;
        if write {
            self.bump();
        }
        match &mut self.repr {
            Repr::Packed(Packed::Rows(r), cache) => {
                if write {
                    if cache.take().is_some() {
                        self.unpacked = self.unpacked.saturating_add(1);
                    }
                    r.written();
                }
                let n = r.len();
                Some((
                    if write {
                        r.data_mut()
                    } else {
                        r.data().cast_mut()
                    },
                    n,
                ))
            }
            _ => None,
        }
    }

    /// The value at `path` (`[i].x`, `[i].pos.x`) of a body packed as rows, when it names a scalar cell.
    pub(crate) fn row_cell(&self, path: &[Proj]) -> Option<Value> {
        let (r, i, c) = self.row_at(path)?;
        Some(r.cell(i, c))
    }

    fn row_at(&self, path: &[Proj]) -> Option<(&RowPack, usize, &RowCell)> {
        let (Proj::Index(i), rest) = path.split_first()? else {
            return None;
        };
        let r = self.rows()?;
        (*i < r.len()).then_some((r, *i, r.layout().path(rest)?))
    }

    /// Run `f` on the scalar cell at `path` of a body packed as rows and store what it leaves there. `Err(f)`: `path`
    /// names no scalar cell of it.
    pub(crate) fn with_row_cell<T, F: FnOnce(&mut Value) -> T>(
        &mut self,
        path: &[Proj],
        f: F,
    ) -> Result<T, F> {
        let Some((r, i, c)) = self.row_at(path) else {
            return Err(f);
        };
        let (mut x, c) = (r.cell(i, c), c.clone());
        let t = f(&mut x);
        self.set_cell(i, &c, x);
        Ok(t)
    }

    /// Store `x` into cell `c` of row `i` of a body packed as rows; a value the cell does not hold unpacks the body for
    /// good and goes into the element.
    pub(crate) fn set_cell(&mut self, i: usize, c: &RowCell, x: Value) {
        self.bump();
        let unpacked = self.rows_unpacked();
        let Repr::Packed(Packed::Rows(r), _) = &mut self.repr else {
            unreachable!("a body packed as rows")
        };
        r.written();
        if !unpacked && r.put_cell(i, c, &x) {
            return;
        }
        let at = r.layout().position(c).expect("a cell of the layout");
        let Value::Struct(s) = &mut self.unpack_in_place()[i] else {
            unreachable!("a row is a struct")
        };
        let field = &mut Rc::make_mut(s).fields[at.0].1;
        match (at.1, field) {
            (None, field) => *field = x,
            (Some(j), Value::Struct(a)) => Rc::make_mut(a).fields[j].1 = x,
            _ => unreachable!("a nested cell is in a struct"),
        }
    }

    /// The elements of an unpacked body (`None` for a packed one: no unpacking).
    pub fn values(&self) -> Option<&Vec<Value>> {
        match &self.repr {
            Repr::Values(v) => Some(v),
            Repr::Packed(..) => None,
        }
    }

    /// A chokepoint door for raw writers: the packed scalars of a packed body, for writing in place (its unpacked
    /// cache dropped). Bumps `gen` when it hands the storage out, so stores machine code later makes through a
    /// pointer taken from it are covered (the body is uniquely owned while the pointer is live).
    pub fn packed_mut(&mut self) -> Option<&mut Packed> {
        if !matches!(self.repr, Repr::Packed(..)) {
            return None;
        }
        self.bump();
        let Repr::Packed(p, cache) = &mut self.repr else { unreachable!("checked above") };
        cache.take();
        Some(p)
    }

    /// A chokepoint door for raw writers: the elements of an unpacked body, for writing in place (`None` for a packed
    /// one: no unpacking). Bumps `gen` when it hands the storage out, as `packed_mut` does.
    pub fn values_mut(&mut self) -> Option<&mut Vec<Value>> {
        if !matches!(self.repr, Repr::Values(_)) {
            return None;
        }
        self.bump();
        let Repr::Values(v) = &mut self.repr else { unreachable!("checked above") };
        Some(v)
    }

    /// `self[i] = x` as a plain replacement (`i < len`); a value the packing cannot hold unpacks first.
    pub fn set_value(&mut self, i: usize, x: Value) {
        self.bump();
        let unpacked = self.rows_unpacked();
        if let Repr::Packed(p, cache) = &mut self.repr {
            if !unpacked && p.put(i, &x) {
                cache.take();
                return;
            }
        }
        self.unpack_in_place()[i] = x;
    }

    /// Element `i` (`i < len`) of a packed body: `f` runs on it, and what it leaves there is the element.
    pub(crate) fn with_element<T>(&mut self, i: usize, f: impl FnOnce(&mut Value) -> T) -> T {
        self.bump();
        let build = match &self.repr {
            Repr::Packed(Packed::Rows(r), cache) => cache.get().is_none() && !r.note_built(),
            Repr::Packed(..) => true,
            Repr::Values(_) => false,
        };
        if !build {
            return f(&mut self.unpack_in_place()[i]);
        }
        let mut x = self.get_value(i).expect("in range");
        let t = f(&mut x);
        self.set_value(i, x);
        t
    }

    /// `pop`, `truncate` and `swap` of a body packed as rows, on the rows (`None` / `false`: not packed as rows, or
    /// `rows_unpacked`).
    pub fn pop_row(&mut self) -> Option<Option<Value>> {
        let r = self.rows()?;
        if self.rows_unpacked() {
            return None;
        }
        let n = r.len();
        let last = n.checked_sub(1).and_then(|i| r.get(i));
        self.truncate_rows(n.saturating_sub(1));
        Some(last)
    }

    pub fn truncate_rows(&mut self, n: usize) -> bool {
        if self.rows().is_none() || self.rows_unpacked() {
            return false;
        }
        if let Some(Packed::Rows(r)) = self.packed_mut() {
            r.truncate(n);
        }
        true
    }

    /// Swap rows `i` and `j` (both in range).
    pub fn swap_rows(&mut self, i: usize, j: usize) -> bool {
        if self.rows().is_none() || self.rows_unpacked() {
            return false;
        }
        if let Some(Packed::Rows(r)) = self.packed_mut() {
            r.swap(i, j);
        }
        true
    }

    /// `push`: an empty vector starts packed when `x` is a packable scalar; a packed one stays packed
    /// while the elements keep its type.
    pub fn push_value(&mut self, x: Value) {
        self.bump();
        let unpacked = self.rows_unpacked();
        match &mut self.repr {
            Repr::Values(v) if v.is_empty() => {
                if let Some(mut p) = Packed::for_value(&x) {
                    p.put(0, &x);
                    self.repr = Repr::Packed(p, OnceCell::new());
                    return;
                }
                v.push(x);
            }
            Repr::Packed(p, cache) => {
                let n = p.len();
                if !unpacked && p.put(n, &x) {
                    cache.take();
                    return;
                }
                self.unpack_in_place().push(x);
            }
            Repr::Values(v) => v.push(x),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::int::IntTy;
    use crate::interpreter::rowpack::{f32_exact, CellTy, FieldTy, RowLayout};
    use crate::interpreter::value::{f32_bits_to_carrier, StructVal};
    use std::rc::Rc;

    fn floats(v: &[f64]) -> VecBody {
        VecBody::from_packed(Packed::Float(v.to_vec(), FloatTy::F64))
    }

    /// Mutant `resnogen` (the index store does not bump) turns this red: a mirror would keep serving the old element.
    #[test]
    fn set_value_bumps_gen() {
        let mut b = floats(&[1.0, 2.0]);
        let g = b.gen();
        b.set_value(0, Value::Float(5.0, FloatTy::F64));
        assert_ne!(b.gen(), g, "a packed index store must move gen");
        let g = b.gen();
        b.set_value(1, Value::str("x"));
        assert_ne!(b.gen(), g, "a store that unpacks must move gen");
        assert_eq!(b.get_value(0).map(|x| format!("{x:?}")), Some(format!("{:?}", Value::Float(5.0, FloatTy::F64))));
    }

    #[test]
    fn every_write_door_bumps_gen() {
        let mut b = floats(&[1.0]);
        let g = b.gen();
        b.push_value(Value::Float(2.0, FloatTy::F64));
        assert_ne!(b.gen(), g, "push_value");
        let g = b.gen();
        b.packed_mut().expect("packed");
        assert_ne!(b.gen(), g, "packed_mut");
        let g = b.gen();
        let _ = &mut *b;
        assert_ne!(b.gen(), g, "DerefMut");
        let g = b.gen();
        b.values_mut().expect("unpacked by DerefMut");
        assert_ne!(b.gen(), g, "values_mut");
        let mut e = VecBody::default();
        let g = e.gen();
        e.push_value(Value::Bool(true));
        assert_ne!(e.gen(), g, "push_value onto an empty body");
    }

    #[test]
    fn reads_leave_gen_alone() {
        let b = floats(&[1.0, 2.0]);
        let g = b.gen();
        let _ = (b.len(), b.get_value(1), b.packed(), b.values(), b.first_is(|_| true), b.first_needs_coerce());
        let _ = &*b; // builds the unpacked cache
        assert_eq!(b.gen(), g);
    }

    #[test]
    fn packed_mut_drops_the_unpacked_cache() {
        let mut b = floats(&[1.0]);
        let _ = &*b;
        assert!(b.unpacked_cache_built());
        if let Some(Packed::Float(v, _)) = b.packed_mut() {
            v[0] = 9.0;
        }
        assert!(!b.unpacked_cache_built());
        assert_eq!(format!("{:?}", b[0]), format!("{:?}", Value::Float(9.0, FloatTy::F64)));
    }

    #[test]
    fn body_id_is_lazy_unique_and_stable() {
        let ids = BodyIds::new();
        let (a, b) = (floats(&[1.0]), floats(&[1.0]));
        assert_eq!(a.id.get(), 0, "no id until asked");
        let ia = a.body_id(&ids);
        assert_ne!(ia, 0);
        assert_eq!(a.body_id(&ids), ia, "stable");
        assert_ne!(b.body_id(&ids), ia, "never shared");
    }

    /// Mutant `resclonekeep` (a clone keeps its source's id) turns this red: a copy-on-write split, written and then
    /// read through the source's mirror, would read the source's bits.
    #[test]
    fn clone_gets_a_fresh_id() {
        let ids = BodyIds::new();
        let src = Rc::new(floats(&[1.0, 2.0]));
        let id = src.body_id(&ids);
        let mut copy = Rc::clone(&src);
        Rc::make_mut(&mut copy).set_value(0, Value::Float(7.0, FloatTy::F64));
        assert_ne!(copy.body_id(&ids), id, "the split copy is a new value");
        assert_eq!(src.body_id(&ids), id, "the source keeps its id");
        assert_eq!(format!("{:?}", src[0]), format!("{:?}", Value::Float(1.0, FloatTy::F64)));
    }

    /// Only numbered bodies are queued when dropped, each on the queue of the source that numbered it.
    #[test]
    fn drops_queue_on_their_own_source() {
        let (ids, other) = (BodyIds::new(), BodyIds::new());
        let (a, b, c) = (floats(&[1.0]), floats(&[2.0]), floats(&[3.0]));
        let ia = a.body_id(&ids);
        let ic = c.body_id(&other);
        drop((a, b, c));
        assert_eq!(ids.take_dropped(), vec![ia]);
        assert_eq!(other.take_dropped(), vec![ic]);
        assert!(ids.take_dropped().is_empty(), "taken once");
    }

    /// A body asked by a second source gets that source's next id, and the first source sees its old id as dropped.
    #[test]
    fn a_second_source_renumbers() {
        let (ids, other) = (BodyIds::new(), BodyIds::new());
        let a = floats(&[1.0]);
        let first = a.body_id(&ids);
        let second = a.body_id(&other);
        assert_eq!((first, second), (1, 1), "each source starts at 1");
        assert_eq!(ids.take_dropped(), vec![first], "the first source frees its mirror");
        assert_eq!(a.body_id(&other), second, "stable under its new source");
        drop(a);
        assert!(ids.take_dropped().is_empty());
        assert_eq!(other.take_dropped(), vec![second]);
    }

    #[test]
    fn debug_shows_the_storage_only() {
        assert_eq!(format!("{:?}", VecBody::default()), "Values([])");
        assert!(format!("{:?}", floats(&[1.0])).starts_with("Packed(Float([1.0], "));
    }

    fn name(s: &str) -> Rc<str> {
        Rc::from(s)
    }

    fn strukt(n: &str, fields: Vec<(&str, Value)>) -> Value {
        Value::Struct(Rc::new(StructVal {
            name: name(n),
            fields: fields.into_iter().map(|(f, x)| (name(f), x)).collect(),
            copy: false,
            uid: 0,
        }))
    }

    fn single(bits: u32) -> Value {
        Value::Float(f32_bits_to_carrier(bits), FloatTy::F32)
    }

    /// `E { p: P { x: f32, on: bool }, w: f32, k: i32, d: f64 }`.
    fn element(x: u32, on: bool, w: u32, k: i128, d: f64) -> Value {
        let p = strukt("P", vec![("x", single(x)), ("on", Value::Bool(on))]);
        strukt(
            "E",
            vec![
                ("p", p),
                ("w", single(w)),
                ("k", Value::Int(k, IntTy::I32)),
                ("d", Value::Float(d, FloatTy::F64)),
            ],
        )
    }

    fn row_layout() -> Rc<RowLayout> {
        let p = FieldTy::Nested {
            name: name("P"),
            copy: false,
            fields: vec![(name("x"), CellTy::F32), (name("on"), CellTy::Bool)],
        };
        let fields = vec![
            (name("p"), p),
            (name("w"), FieldTy::Cell(CellTy::F32)),
            (name("k"), FieldTy::Cell(CellTy::Int(IntTy::I32))),
            (name("d"), FieldTy::Cell(CellTy::F64)),
        ];
        Rc::new(RowLayout::new(name("E"), false, fields).expect("a layout"))
    }

    /// Bit patterns an f32 cell must keep: zeros, infinities, quiet and signalling NaNs with a payload, a subnormal.
    const SINGLES: [u32; 8] = [
        0,
        0x8000_0000,
        0x7f80_0000,
        0xff80_0000,
        0x7fc0_0001,
        0x7fa0_0000,
        1,
        0x3dcc_cccd,
    ];

    fn elements() -> Vec<Value> {
        SINGLES
            .iter()
            .enumerate()
            .map(|(i, b)| {
                element(
                    *b,
                    i % 2 == 0,
                    SINGLES[7 - i],
                    i as i128 - 4,
                    i as f64 * -0.1,
                )
            })
            .collect()
    }

    fn rows() -> VecBody {
        let mut b = VecBody::from(elements());
        assert!(b.pack_rows(&row_layout()), "the elements fit");
        b
    }

    /// Every bit of `x` (`Debug` prints a NaN without its payload).
    fn exact(x: &Value) -> String {
        match x {
            Value::Struct(s) => format!(
                "{}{}{}[{}]",
                s.name,
                s.copy,
                s.uid,
                s.fields
                    .iter()
                    .map(|(n, x)| format!("{n}:{}", exact(x)))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Value::Float(f, t) => format!("{:016x}{t:?}", f.to_bits()),
            x => format!("{x:?}"),
        }
    }

    fn all(b: &VecBody) -> Vec<String> {
        (0..b.len())
            .map(|i| exact(&b.get_value(i).expect("in range")))
            .collect()
    }

    fn cell(path: &[&str]) -> crate::interpreter::rowpack::RowCell {
        row_layout().named(path).expect("a cell").clone()
    }

    #[test]
    fn packed_rows_hold_every_element_bit_for_bit() {
        let want: Vec<String> = elements().iter().map(exact).collect();
        let b = rows();
        assert_eq!(
            b.rows().expect("rows").layout().stride(),
            32,
            "two eight-byte cells, two f32s, one bool"
        );
        assert_eq!(all(&b), want, "one by one");
        assert_eq!(b.iter().map(exact).collect::<Vec<_>>(), want, "unpacked");
        assert!(b.rows().is_some(), "reading does not unpack");
        assert!(b.get_value(8).is_none());
        let c = b.clone();
        assert_eq!(all(&c), want, "a copy");
    }

    /// An element that reading back would change does not qualify, and leaves the vector as it was.
    #[test]
    fn an_element_that_does_not_fit_is_not_packed() {
        assert!(f32_exact(0.5) && !f32_exact(0.1) && !f32_exact(16777217.0));
        let with = |f: &dyn Fn(&mut StructVal)| {
            let Value::Struct(mut s) = element(1, true, 2, 3, 4.0) else {
                unreachable!()
            };
            f(Rc::make_mut(&mut s));
            Value::Struct(s)
        };
        let bad = [
            (
                "an f32 no f32 equals",
                with(&|s| s.fields[1].1 = Value::Float(0.1, FloatTy::F32)),
            ),
            (
                "an f64 in an f32 field",
                with(&|s| s.fields[1].1 = Value::Float(0.5, FloatTy::F64)),
            ),
            (
                "another integer width",
                with(&|s| s.fields[2].1 = Value::Int(1, IntTy::I64)),
            ),
            (
                "a scalar in the nested struct's place",
                with(&|s| s.fields[0].1 = Value::Bool(true)),
            ),
            ("a destructor", with(&|s| s.uid = 7)),
            ("a `Copy` struct", with(&|s| s.copy = true)),
            ("another struct", with(&|s| s.name = name("F"))),
            (
                "a field more",
                with(&|s| s.fields.push((name("z"), Value::Bool(true)))),
            ),
            ("another field name", with(&|s| s.fields[1].0 = name("v"))),
        ];
        for (what, x) in bad {
            let mut items = elements();
            items.push(x.clone());
            let want: Vec<String> = items.iter().map(exact).collect();
            let mut b = VecBody::from(items);
            assert!(!b.pack_rows(&row_layout()), "{what}: packed");
            assert_eq!(all(&b), want, "{what}");
            // the same value stored into a packed vector unpacks it and is kept
            let mut b = rows();
            b.set_value(2, x.clone());
            assert!(b.rows().is_none(), "{what}: still packed");
            assert_eq!(
                exact(&b.get_value(2).expect("in range")),
                exact(&x),
                "{what}"
            );
            assert_eq!(
                all(&b)[3..],
                elements().iter().map(exact).collect::<Vec<_>>()[3..],
                "{what}: the others"
            );
        }
    }

    /// A reader that asks for the unpacked vector between two writes, over and over (a slice in a loop, the elements a
    /// writing loop reads whole), has it unpacked once: the first write after it keeps the unpacked form.
    #[test]
    fn a_write_after_the_whole_vector_was_unpacked_keeps_it_unpacked() {
        type Write = (&'static str, fn(&mut VecBody));
        let writes: &[Write] = &[
            ("cell", |b| {
                b.set_cell(1, &cell(&["w"]), single(0x4000_0000))
            }),
            ("element", |b| b.set_value(0, element(9, false, 9, 9, 9.0))),
            ("in place", |b| b.with_element(2, |_| ())),
            ("push", |b| b.push_value(element(9, false, 9, 9, 9.0))),
        ];
        for (what, write) in writes {
            let mut b = rows();
            write(&mut b);
            assert!(b.rows().is_some(), "{what}: a write alone unpacks nothing");
            assert_eq!(b.iter().count(), b.len());
            write(&mut b);
            assert!(
                b.rows().is_none(),
                "{what}: the next reader would unpack every element again"
            );
        }
        let mut b = rows();
        assert_eq!(b.iter().count(), b.len());
        assert!(
            !b.truncate_rows(4) && !b.swap_rows(0, 1) && b.pop_row().is_none(),
            "left to the unpacked vector"
        );
        // element by element, read and written back: unpacked once the budget of built elements is spent
        let mut b = rows();
        for i in 0..100 {
            let i = i % b.len();
            let x = b.get_value(i).expect("in range");
            b.set_value(i, x);
        }
        assert!(b.rows().is_none(), "still packed");
        assert_eq!(all(&b), elements().iter().map(exact).collect::<Vec<_>>());
    }

    /// Mutant "no limit" turns this red: a frame loop that packs the vector for one loop and unpacks it for the next
    /// would do both every frame. A loop that gets no view writes through the interpreter's doors.
    #[test]
    fn a_vector_unpacked_again_and_again_is_left_unpacked() {
        for interpreter_writes in [false, true] {
            let mut b = VecBody::from(elements());
            let mut packed = 0;
            for _ in 0..100 {
                if b.pack_rows(&row_layout()) {
                    packed += 1;
                    b.rows_ptr(true).expect("packed as rows");
                } else {
                    b.set_value(0, element(9, false, 9, 9, 9.0));
                }
                assert_eq!(b.iter().count(), b.len());
                if interpreter_writes {
                    b.set_value(0, element(9, false, 9, 9, 9.0));
                }
            }
            assert!((1..=5).contains(&packed), "packed {packed} times");
            assert!(b.rows().is_none());
        }
        let mut b = VecBody::from(elements());
        for _ in 0..100 {
            assert!(
                b.pack_rows(&row_layout()) && b.rows_ptr(true).is_some(),
                "written only: stays packed"
            );
        }
    }

    /// Two names of one vector have a view each: building the second leaves the rows under the first, over the limit too.
    #[test]
    fn packing_again_never_frees_rows_a_view_holds() {
        let mut b = VecBody::from(elements());
        assert!(b.pack_rows(&row_layout()));
        for _ in 0..8 {
            let _ = b.iter().count();
            let (view, _) = b.rows_ptr(true).expect("packed as rows");
            b.pack_rows(&row_layout());
            assert_eq!(
                b.rows_ptr(false).map(|p| p.0),
                Some(view),
                "the rows under a live view were freed"
            );
        }
        // with the unpacked view built the vector is refused, and still not touched
        let (view, _) = b.rows_ptr(false).expect("packed as rows");
        assert_eq!(b.iter().count(), b.len());
        assert!(!b.pack_rows(&row_layout()), "over the limit");
        assert_eq!(
            b.rows_ptr(false).map(|p| p.0),
            Some(view),
            "refusing frees nothing"
        );
    }

    /// Every way to write a vector packed as rows moves `gen` (a mirror must notice) and drops the elements built before.
    #[test]
    fn every_write_to_packed_rows_is_seen() {
        type Write = (&'static str, fn(&mut VecBody), fn(&mut Vec<Value>));
        fn field(x: &mut Value, i: usize) -> &mut Value {
            let Value::Struct(s) = x else { unreachable!() };
            &mut Rc::make_mut(s).fields[i].1
        }
        let writes: &[Write] = &[
            (
                "cell",
                |b| b.set_cell(1, &cell(&["w"]), single(0x4000_0000)),
                |v| *field(&mut v[1], 1) = single(0x4000_0000),
            ),
            (
                "nested cell",
                |b| b.set_cell(1, &cell(&["p", "x"]), single(0x7fa0_0001)),
                |v| *field(field(&mut v[1], 0), 0) = single(0x7fa0_0001),
            ),
            (
                "cell of another type",
                |b| b.set_cell(3, &cell(&["w"]), Value::Float(0.1, FloatTy::F32)),
                |v| *field(&mut v[3], 1) = Value::Float(0.1, FloatTy::F32),
            ),
            (
                "nested cell of another type",
                |b| b.set_cell(3, &cell(&["p", "on"]), Value::Unit),
                |v| *field(field(&mut v[3], 0), 1) = Value::Unit,
            ),
            (
                "element",
                |b| b.set_value(0, element(9, false, 9, 9, 9.0)),
                |v| v[0] = element(9, false, 9, 9, 9.0),
            ),
            (
                "in place",
                |b| b.with_element(2, |x| *field(x, 2) = Value::Int(77, IntTy::I32)),
                |v| *field(&mut v[2], 2) = Value::Int(77, IntTy::I32),
            ),
            (
                "push",
                |b| b.push_value(element(9, false, 9, 9, 9.0)),
                |v| v.push(element(9, false, 9, 9, 9.0)),
            ),
            (
                "pop",
                |b| drop(b.pop_row().unwrap_or_else(|| b.pop())),
                |v| drop(v.pop()),
            ),
            (
                "truncate",
                |b| {
                    if !b.truncate_rows(3) {
                        b.truncate(3);
                    }
                },
                |v| v.truncate(3),
            ),
            (
                "swap",
                |b| {
                    if !b.swap_rows(1, 6) {
                        b.swap(1, 6);
                    }
                },
                |v| v.swap(1, 6),
            ),
            ("as a slice", |b| b.reverse(), |v| v.reverse()),
        ];
        for ((what, write, model), built) in writes.iter().flat_map(|w| [(w, true), (w, false)]) {
            let (mut b, mut v) = (rows(), elements());
            if built {
                assert_eq!(b.iter().count(), 8);
            }
            let g = b.gen();
            write(&mut b);
            model(&mut v);
            assert_ne!(b.gen(), g, "{what}: gen");
            let want: Vec<String> = v.iter().map(exact).collect();
            assert_eq!(all(&b), want, "{what}: one by one");
            assert_eq!(
                b.iter().map(exact).collect::<Vec<_>>(),
                want,
                "{what}: unpacked"
            );
        }
        let mut b = rows();
        b.truncate_rows(0);
        assert!(b.pop_row().is_some_and(|x| x.is_none()), "nothing to pop");
        assert_eq!(b.len(), 0);
    }

    /// A raw writer gets the rows only through a door that moves `gen`; a reader's leaves it.
    #[test]
    fn the_door_to_the_rows_moves_gen_for_a_writer_only() {
        let mut b = rows();
        assert_eq!(b.iter().count(), 8);
        let g = b.gen();
        let (_, n) = b.rows_ptr(false).expect("rows");
        assert_eq!((n, b.gen()), (8, g));
        let (p, _) = b.rows_ptr(true).expect("rows");
        assert_ne!(b.gen(), g);
        let at = cell(&["w"]).at as usize;
        // SAFETY: row 0 of a live, uniquely owned body; `at` is the offset of an f32 cell in it.
        unsafe { p.cast::<u8>().add(at).cast::<u32>().write(0x4080_0000) };
        assert_eq!(
            exact(
                &b.row_cell(&[Proj::Index(0), Proj::Field(name("w"))])
                    .expect("a cell")
            ),
            exact(&single(0x4080_0000))
        );
        assert_eq!(
            exact(&b[0]),
            exact(&element(0, true, 0x4080_0000, -4, -0.0)),
            "no element built before the write is served"
        );
        assert!(
            floats(&[1.0]).rows_ptr(true).is_none() && !floats(&[1.0]).pack_rows(&row_layout())
        );
    }
}
