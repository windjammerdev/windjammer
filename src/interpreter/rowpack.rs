//! Packed struct rows: a vector whose elements are structs of one declared layout (scalar fields, and structs of
//! scalar fields one level down), held as one flat buffer instead of a heap struct of boxed fields per element.
//!
//! The first loop machine code compiled over such a vector packs it (`resolved/jit/rows.rs`): an `f32` field then takes
//! four bytes at a fixed offset and is loaded and stored as an `f32`. Everybody else asks `VecBody` the questions it
//! always did (`get_value`, `set_value`, the unpacked `&Vec<Value>`) and gets the same elements.
//!
//! **What is packed.** An element qualifies only when it is, field for field and tag for tag, what reading it back out
//! of the buffer would build: the layout's struct name, `Copy` flag and field names, no destructor identity
//! (`uid == 0`), every cell exactly the layout's type, every integer in its width, and every `f32` cell a value an `f32`
//! holds, bit for bit (NaN payloads and signalling NaNs included; an `f32`-tagged carrier that no `f32` equals does not
//! qualify). A struct has no identity in the language (F1 of `docs/design/interp-struct-vec-loops.md`), so an element
//! that something else also holds may be packed: the buffer has its own copy, as copy-on-write would have made.
//!
//! Soundness: `docs/design/interp-soundness/f32-packed-rows.md`.

use super::int::IntTy;
use super::value::{carrier_to_f32_bits, f32_bits_to_carrier, FloatTy, Proj, StructVal, Value};
use std::cell::Cell;
use std::rc::Rc;

/// The type of one packed cell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellTy {
    /// One byte, 0 or 1.
    Bool,
    /// Eight bytes: the value, as `i64` (a `u64` / `usize`: its unsigned pattern).
    Int(IntTy),
    /// Eight bytes.
    F64,
    /// Four bytes.
    F32,
}

impl CellTy {
    fn bytes(self) -> u32 {
        match self {
            CellTy::Bool => 1,
            CellTy::F32 => 4,
            CellTy::Int(_) | CellTy::F64 => 8,
        }
    }
}

/// A named cell and its byte offset in the row.
#[derive(Clone, PartialEq, Debug)]
pub struct RowCell {
    pub name: Rc<str>,
    pub ty: CellTy,
    pub at: u32,
}

/// One field of the element struct, in declaration order.
#[derive(Clone, PartialEq, Debug)]
pub enum RowField {
    Cell(RowCell),
    /// A struct whose fields are all scalars, flattened into the row.
    Nested {
        field: Rc<str>,
        name: Rc<str>,
        copy: bool,
        cells: Vec<RowCell>,
    },
}

/// The layout of a packed row: what every element is, and where its cells are.
#[derive(PartialEq, Debug)]
pub struct RowLayout {
    name: Rc<str>,
    copy: bool,
    fields: Vec<RowField>,
    /// Bytes per row, a multiple of 8.
    stride: u32,
}

/// The types of a struct's fields, as the caller of [`RowLayout::new`] knows them.
pub enum FieldTy {
    Cell(CellTy),
    Nested {
        name: Rc<str>,
        copy: bool,
        fields: Vec<(Rc<str>, CellTy)>,
    },
}

/// Is `x` (an `f32`-tagged carrier) a value an `f32` holds, bit for bit?
#[inline(always)]
pub fn f32_exact(x: f64) -> bool {
    (x as f32 as f64).to_bits() == x.to_bits()
        || (x.is_nan() && f32_bits_to_carrier(carrier_to_f32_bits(x)).to_bits() == x.to_bits())
}

impl RowLayout {
    /// The layout of a struct with these fields (declaration order), or `None` when it has none. The eight-byte cells come
    /// first in the row, then the `f32`s, then the `bool`s, so every cell is aligned to its size.
    pub fn new(name: Rc<str>, copy: bool, fields: Vec<(Rc<str>, FieldTy)>) -> Option<RowLayout> {
        let mut at = [8u32, 4, 1].map(|b| (b, 0u32));
        let tys = |t: &FieldTy| -> Vec<CellTy> {
            match t {
                FieldTy::Cell(c) => vec![*c],
                FieldTy::Nested { fields, .. } => fields.iter().map(|(_, c)| *c).collect(),
            }
        };
        let count = |b: u32| {
            fields
                .iter()
                .flat_map(|(_, t)| tys(t))
                .filter(|c| c.bytes() == b)
                .count() as u32
        };
        let (eights, fours, ones) = (count(8) * 8, count(4) * 4, count(1));
        at[1].1 = eights;
        at[2].1 = eights + fours;
        let mut place = |ty: CellTy| {
            let slot = at
                .iter_mut()
                .find(|(b, _)| *b == ty.bytes())
                .expect("a cell size");
            let o = slot.1;
            slot.1 += ty.bytes();
            o
        };
        let fields: Vec<RowField> = fields
            .into_iter()
            .map(|(n, t)| match t {
                FieldTy::Cell(ty) => RowField::Cell(RowCell {
                    name: n,
                    ty,
                    at: place(ty),
                }),
                FieldTy::Nested { name, copy, fields } => {
                    let cells = fields
                        .into_iter()
                        .map(|(n, ty)| RowCell {
                            name: n,
                            ty,
                            at: place(ty),
                        })
                        .collect();
                    RowField::Nested {
                        field: n,
                        name,
                        copy,
                        cells,
                    }
                }
            })
            .collect();
        let stride = (eights + fours + ones).div_ceil(8) * 8;
        (stride > 0).then_some(RowLayout {
            name,
            copy,
            fields,
            stride,
        })
    }

    pub fn stride(&self) -> u32 {
        self.stride
    }

    /// The cell of field `i`, or of field `j` of the struct in field `i`.
    pub fn cell(&self, i: usize, j: Option<usize>) -> Option<&RowCell> {
        match (self.fields.get(i)?, j) {
            (RowField::Cell(c), None) => Some(c),
            (RowField::Nested { cells, .. }, Some(j)) => cells.get(j),
            _ => None,
        }
    }

    /// Where `c` is in the element: its field, and its field in that field's struct when it is nested.
    pub(super) fn position(&self, c: &RowCell) -> Option<(usize, Option<usize>)> {
        self.fields.iter().enumerate().find_map(|(i, f)| match f {
            RowField::Cell(x) => (x.at == c.at).then_some((i, None)),
            RowField::Nested { cells, .. } => cells
                .iter()
                .position(|x| x.at == c.at)
                .map(|j| (i, Some(j))),
        })
    }

    /// The cell the field path `path` names (`.x`, `.pos.x`); `None`: not a cell of this layout.
    pub(crate) fn path(&self, path: &[Proj]) -> Option<&RowCell> {
        let Proj::Field(f) = path.first()? else {
            return None;
        };
        let field = self.fields.iter().find(|x| match x {
            RowField::Cell(c) => same(&c.name, f),
            RowField::Nested { field, .. } => same(field, f),
        })?;
        match (field, &path[1..]) {
            (RowField::Cell(c), []) => Some(c),
            (RowField::Nested { cells, .. }, [Proj::Field(g)]) => {
                cells.iter().find(|c| same(&c.name, g))
            }
            _ => None,
        }
    }

    /// `path` for field names (`["x"]`, `["pos", "x"]`).
    pub(crate) fn named(&self, names: &[&str]) -> Option<&RowCell> {
        let (first, rest) = names.split_first()?;
        self.fields.iter().find_map(|f| match (f, rest) {
            (RowField::Cell(c), []) => (*c.name == **first).then_some(c),
            (RowField::Nested { field, cells, .. }, [g]) if **field == **first => {
                cells.iter().find(|c| *c.name == **g)
            }
            _ => None,
        })
    }

    /// Does `path`, a prefix of a cell's, name a struct of the element (the element itself, or its nested struct)?
    pub(crate) fn is_struct(&self, path: &[Proj]) -> bool {
        match path {
            [] => true,
            [Proj::Field(f)] => self
                .fields
                .iter()
                .any(|x| matches!(x, RowField::Nested { field, .. } if same(field, f))),
            _ => false,
        }
    }

    /// Would reading `x` back out of a row build exactly `x`?
    fn fits(&self, x: &Value) -> bool {
        let Value::Struct(s) = x else { return false };
        s.uid == 0
            && s.copy == self.copy
            && same(&s.name, &self.name)
            && s.fields.len() == self.fields.len()
            && s.fields
                .iter()
                .zip(&self.fields)
                .all(|((n, x), f)| match f {
                    RowField::Cell(c) => same(n, &c.name) && cell_fits(x, c.ty),
                    RowField::Nested {
                        field,
                        name,
                        copy,
                        cells,
                    } => {
                        let Value::Struct(a) = x else { return false };
                        same(n, field)
                            && a.uid == 0
                            && a.copy == *copy
                            && same(&a.name, name)
                            && a.fields.len() == cells.len()
                            && a.fields
                                .iter()
                                .zip(cells)
                                .all(|((m, y), c)| same(m, &c.name) && cell_fits(y, c.ty))
                    }
                })
    }
}

#[inline(always)]
fn same(a: &Rc<str>, b: &Rc<str>) -> bool {
    Rc::ptr_eq(a, b) || **a == **b
}

/// Does `x` have exactly the type `ty`, and a value its cell holds?
#[inline(always)]
fn cell_fits(x: &Value, ty: CellTy) -> bool {
    match (x, ty) {
        (Value::Float(x, FloatTy::F32), CellTy::F32) => f32_exact(*x),
        (Value::Float(_, FloatTy::F64), CellTy::F64) | (Value::Bool(_), CellTy::Bool) => true,
        (Value::Int(i, t), CellTy::Int(u)) => {
            *t == u
                && if matches!(t, IntTy::U64 | IntTy::Usize) {
                    u64::try_from(*i).is_ok()
                } else {
                    i64::try_from(*i).is_ok()
                }
        }
        _ => false,
    }
}

/// The rows of a packed vector of structs.
#[derive(Clone, Debug)]
pub struct RowPack {
    layout: Rc<RowLayout>,
    /// `len * stride` bytes (`u64`s, so every row is aligned to 8).
    data: Vec<u64>,
    len: usize,
    /// Whole elements built since the last packing or cache (`VecBody::get_value`, `with_element`).
    built: Cell<u32>,
}

impl RowPack {
    /// The elements of `items` packed, or `None` when one does not fit `layout`.
    pub(super) fn pack(items: &[Value], layout: &Rc<RowLayout>) -> Option<RowPack> {
        if !items.iter().all(|x| layout.fits(x)) {
            return None;
        }
        let words = layout.stride as usize / 8;
        let mut p = RowPack {
            layout: layout.clone(),
            data: vec![0; items.len() * words],
            len: items.len(),
            built: Cell::new(0),
        };
        for (i, x) in items.iter().enumerate() {
            p.write(i, x);
        }
        Some(p)
    }

    pub fn layout(&self) -> &Rc<RowLayout> {
        &self.layout
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The rows were written: the elements built so far no longer count (`note_built`).
    pub(super) fn written(&self) {
        self.built.set(0);
    }

    /// The address of row 0 (rows are `stride` bytes apart; valid until the vector grows, shrinks or unpacks).
    pub(super) fn data_mut(&mut self) -> *mut u64 {
        self.data.as_mut_ptr()
    }

    pub(super) fn data(&self) -> *const u64 {
        self.data.as_ptr()
    }

    /// Note one more element built; have as many been built as the vector is long (its unpacked form would have been
    /// cheaper)?
    pub(super) fn note_built(&self) -> bool {
        let n = self.built.get().saturating_add(1);
        self.built.set(n);
        n as usize > self.len + 16
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: a `u64` buffer is `8 * len` initialized bytes, and `u8` has no alignment.
        unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast(), self.data.len() * 8) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as `bytes`; every byte pattern is a `u64`.
        unsafe {
            std::slice::from_raw_parts_mut(self.data.as_mut_ptr().cast(), self.data.len() * 8)
        }
    }

    /// The value of cell `c` of row `i` (`i < len`).
    pub(crate) fn cell(&self, i: usize, c: &RowCell) -> Value {
        let at = i * self.layout.stride as usize + c.at as usize;
        let b = self.bytes();
        let eight = |b: &[u8]| i64::from_ne_bytes(b[at..at + 8].try_into().expect("eight bytes"));
        match c.ty {
            CellTy::Bool => Value::Bool(b[at] != 0),
            CellTy::F32 => Value::Float(
                f32_bits_to_carrier(u32::from_ne_bytes(
                    b[at..at + 4].try_into().expect("four bytes"),
                )),
                FloatTy::F32,
            ),
            CellTy::F64 => Value::Float(f64::from_bits(eight(b) as u64), FloatTy::F64),
            CellTy::Int(t @ (IntTy::U64 | IntTy::Usize)) => Value::Int(eight(b) as u64 as i128, t),
            CellTy::Int(t) => Value::Int(eight(b) as i128, t),
        }
    }

    /// Store `x` into cell `c` of row `i` when it has the cell's type and a value the cell holds.
    pub(super) fn put_cell(&mut self, i: usize, c: &RowCell, x: &Value) -> bool {
        cell_fits(x, c.ty) && {
            self.write_cell(i, c, x);
            true
        }
    }

    fn write_cell(&mut self, i: usize, c: &RowCell, x: &Value) {
        let at = i * self.layout.stride as usize + c.at as usize;
        let b = self.bytes_mut();
        match (x, c.ty) {
            (Value::Bool(x), CellTy::Bool) => b[at] = *x as u8,
            (Value::Float(x, _), CellTy::F32) => {
                b[at..at + 4].copy_from_slice(&carrier_to_f32_bits(*x).to_ne_bytes())
            }
            (Value::Float(x, _), CellTy::F64) => {
                b[at..at + 8].copy_from_slice(&x.to_bits().to_ne_bytes())
            }
            (Value::Int(x, _), CellTy::Int(_)) => {
                b[at..at + 8].copy_from_slice(&(*x as i64).to_ne_bytes())
            }
            _ => unreachable!("checked by `cell_fits`"),
        }
    }

    /// Write an element that fits the layout into row `i`.
    fn write(&mut self, i: usize, x: &Value) {
        let Value::Struct(s) = x else {
            unreachable!("checked by `fits`")
        };
        let layout = self.layout.clone();
        for ((_, x), f) in s.fields.iter().zip(&layout.fields) {
            match (f, x) {
                (RowField::Cell(c), x) => self.write_cell(i, c, x),
                (RowField::Nested { cells, .. }, Value::Struct(a)) => {
                    for ((_, y), c) in a.fields.iter().zip(cells) {
                        self.write_cell(i, c, y);
                    }
                }
                _ => unreachable!("checked by `fits`"),
            }
        }
    }

    /// Element `i`, built from its row.
    pub(super) fn get(&self, i: usize) -> Option<Value> {
        if i >= self.len {
            return None;
        }
        let fields = self
            .layout
            .fields
            .iter()
            .map(|f| match f {
                RowField::Cell(c) => (c.name.clone(), self.cell(i, c)),
                RowField::Nested {
                    field,
                    name,
                    copy,
                    cells,
                } => {
                    let inner = cells
                        .iter()
                        .map(|c| (c.name.clone(), self.cell(i, c)))
                        .collect();
                    (
                        field.clone(),
                        Value::Struct(Rc::new(StructVal {
                            name: name.clone(),
                            fields: inner,
                            copy: *copy,
                            uid: 0,
                        })),
                    )
                }
            })
            .collect();
        Some(Value::Struct(Rc::new(StructVal {
            name: self.layout.name.clone(),
            fields,
            copy: self.layout.copy,
            uid: 0,
        })))
    }

    pub(super) fn unpack(&self) -> Vec<Value> {
        (0..self.len)
            .map(|i| self.get(i).expect("in range"))
            .collect()
    }

    /// Store element `x` at `i`, or append it when `i == len`; `false` (nothing changed) when it does not fit.
    pub(super) fn put(&mut self, i: usize, x: &Value) -> bool {
        if !self.layout.fits(x) {
            return false;
        }
        if i == self.len {
            self.data
                .resize(self.data.len() + self.layout.stride as usize / 8, 0);
            self.len += 1;
        }
        self.write(i, x);
        true
    }

    pub(super) fn truncate(&mut self, n: usize) {
        if n < self.len {
            self.data.truncate(n * self.layout.stride as usize / 8);
            self.len = n;
        }
    }

    pub(super) fn swap(&mut self, i: usize, j: usize) {
        let w = self.layout.stride as usize / 8;
        for k in 0..w {
            self.data.swap(i * w + k, j * w + k);
        }
    }
}
