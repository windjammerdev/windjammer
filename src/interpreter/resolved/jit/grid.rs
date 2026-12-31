//! Grid views: `v[i][j]` on a `Vec` of `Vec`s of scalars, read and written in place by machine code
//! (docs/design/interp-soundness/grid-views.md).
//!
//! Per vector a unit indexes twice (`GridPlan`), the context keeps a table with one entry per row: the address of the
//! row's packed elements, how many of them may be read, and how many may be written. An entry starts empty (both
//! counts 0, so the bounds check of every access fails) and is filled by the helper that serves the first access to
//! its row, so nothing is scanned: a row costs one helper call.
//!
//! An entry is readable while the row it names is alive and keeps its storage. The outer vector holds the row, so only
//! something that writes to the outer vector or to the row could change that: closure code, a store through this or
//! another local, a push. All of them go through a helper, and every helper that can reach a row empties the tables
//! (`Ctx::clear_grids`). An entry is writable only when a store through the helper has just made the outer vector and
//! the row uniquely owned (the walker's copy-on-write), so a store in place has nothing left to copy.
//!
//! Untyped literals: a row packed as literals holds the same bits as one packed as `f64` or `i64`. All rows have one
//! element type in the program, so once the unit was compiled for `f64` elements (the first row holds them) a row
//! still packed as literals is read as `f64` too.

use super::kinds::{bits, from_code, mutant, Ty};
use super::lower::{Lo, Val};
use super::rt::{self, view_elem, Ctx};
use crate::interpreter::eval_stmt::retag;
use crate::interpreter::int::IntTy;
use crate::interpreter::value::{FloatTy, Value};
use crate::interpreter::vecbody::{Packed, VecBody};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, MemFlags, Value as V};
use std::rc::Rc;

/// Vectors of vectors one unit reaches through views; further ones use the helpers.
pub(crate) const GRIDS: usize = 6;
/// Helper calls pay for emptying a table: each gives this much credit, and a table of `n` rows costs `n / 8`.
const CREDIT_PER_MISS: i64 = 8;

/// A vector of vectors a unit indexes: its slot, its elements' type and its index among the unit's grids.
pub(crate) struct GridPlan {
    slot: usize,
    ty: Ty,
    idx: usize,
}

/// One table (`Ctx::grids`), read by machine code: `len` rows (0: no table), `tbl` the address of the entries.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct GridView {
    len: i64,
    tbl: i64,
}

/// A row: the address of its elements, and how many machine code may read and write.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct GridRow {
    ptr: i64,
    read: i64,
    write: i64,
}

/// The tables of a run, kept with the unit for the next one.
#[derive(Default)]
pub(crate) struct Grids {
    pub(crate) views: [GridView; GRIDS],
    pub(crate) tbls: [Vec<GridRow>; GRIDS],
    credit: i64,
    /// Rows entered into a table (added to `FastHits::gridrow` when the unit leaves).
    pub(crate) filled: u64,
}

impl Ctx {
    /// Forget every grid view (the tables are kept for reuse).
    pub(crate) fn clear_grids(&mut self) {
        for g in &mut self.grids.views {
            g.len = 0;
        }
    }
}

/// The bits of element `x` for a unit compiled for elements of type `want`: an untyped literal among `f64`s or `i64`s
/// is one of them (module docs).
fn elem_bits(x: &Value, want: Ty) -> Option<i64> {
    match (x, want) {
        (Value::Float(f, FloatTy::Lit), Ty::Flt(FloatTy::F64)) => Some(f.to_bits() as i64),
        (Value::Int(i, IntTy::Lit), Ty::Int(IntTy::I64)) => i64::try_from(*i).ok(),
        _ => bits(x, want),
    }
}

/// The packed elements of `row` when they can be used as `want` (as `elem_bits`): their address and number.
fn packed_row(row: &VecBody, want: Ty) -> Option<(i64, i64)> {
    Some(match (row.packed()?, want) {
        (Packed::Bool(v), Ty::Bool) => (v.as_ptr() as i64, v.len() as i64),
        (Packed::Int(v, t), Ty::Int(w)) if *t == w || (*t == IntTy::Lit && w == IntTy::I64) => {
            (v.as_ptr() as i64, v.len() as i64)
        }
        (Packed::Float(v, t), Ty::Flt(w))
            if *t == w || (*t == FloatTy::Lit && w == FloatTy::F64) =>
        {
            (v.as_ptr() as i64, v.len() as i64)
        }
        _ => return None,
    })
}

/// Enter row `i` of `rows` into the table of grid `plan`, emptying a table first when there is none and the credit
/// covers it. A grid past the last table (`GRIDS`) has none: its accesses stay with the helpers.
fn enter(g: &mut Grids, plan: &GridPlan, rows: usize, i: usize, row: GridRow) {
    if plan.idx >= GRIDS {
        return;
    }
    g.credit += CREDIT_PER_MISS;
    if g.views[plan.idx].len != rows as i64 {
        let cost = rows as i64 / 8;
        if g.credit < cost {
            return;
        }
        g.credit -= cost;
        let t = &mut g.tbls[plan.idx];
        t.clear();
        t.resize(rows, GridRow::default());
        g.views[plan.idx] = GridView {
            len: rows as i64,
            tbl: t.as_ptr() as i64,
        };
    }
    g.tbls[plan.idx][i] = row;
    g.filled += 1;
}

/// `v[i][j]`, an element of the type `plan` names. Reads only.
pub(crate) unsafe extern "C" fn grid_get(
    c: *mut Ctx,
    plan: i64,
    i: i64,
    it: i64,
    j: i64,
    jt: i64,
) -> i64 {
    // SAFETY: `plan` is a `GridPlan` the unit's plan keeps alive; the context as in `rt::with_slot`.
    let plan = unsafe { &*(plan as *const GridPlan) };
    let mut fill = None;
    let r = unsafe {
        rt::with_cell(c, plan.slot as i64, |v| {
            let (i, j) = (rt::index(i, it)?, rt::index(j, jt)?);
            let Value::Vec(rows) = v else { return None };
            let Value::Vec(row) = rows.values()?.get(i)? else {
                return None;
            };
            fill = packed_row(row, plan.ty).map(|(ptr, n)| {
                (
                    rows.len(),
                    i,
                    GridRow {
                        ptr,
                        read: n,
                        write: 0,
                    },
                )
            });
            elem_bits(&row.get_value(j)?, plan.ty)
        })
    };
    // SAFETY: as above (the helper's borrow of the local is over).
    let ctx = unsafe { &mut *c };
    if let (Some((n, i, row)), 0, false) =
        (fill, ctx.fail, unsafe { (*ctx.it).fast_off("gridrow") })
    {
        enter(&mut ctx.grids, plan, n, i, row);
    }
    r
}

/// `v[i][j] = x`: the walker's store, copy-on-write on both levels, `retag` against the old element.
pub(crate) unsafe extern "C" fn grid_set(
    c: *mut Ctx,
    plan: i64,
    i: i64,
    it: i64,
    j: i64,
    jt: i64,
    x: i64,
    xt: i64,
) -> i64 {
    // SAFETY: as in `grid_get`.
    let plan = unsafe { &*(plan as *const GridPlan) };
    unsafe { (*c).clear_rows() };
    // test-only mutant `gridshared` (debug builds): a row someone else also holds is written where it is
    let through = unsafe { mutant(&*(*c).it, "gridshared") };
    let keep = unsafe { (*c).keeps_types() };
    let mut moved = false;
    let mut fill = None;
    let r = unsafe {
        rt::with_cell_mut(c, plan.slot as i64, |v| {
            let (i, j) = (rt::index(i, it)?, rt::index(j, jt)?);
            let x = super::kinds::value(x, from_code(xt)?);
            let Value::Vec(rows) = v else { return None };
            // both indexes are checked before anything is made unique
            let shared = match rows.values()?.get(i)? {
                Value::Vec(row) if j < row.len() => Rc::strong_count(row) > 1,
                _ => return None,
            };
            // a copy of either level leaves other views on the old one
            moved = shared || Rc::get_mut(rows).is_none();
            let rows = Rc::make_mut(rows).values_mut()?;
            let n = rows.len();
            let Value::Vec(row) = &mut rows[i] else {
                return None;
            };
            if through && shared {
                // SAFETY (mutant only): the row is alive; the write is the deliberate fault
                let row = &mut *(Rc::as_ptr(row) as *mut VecBody);
                let old = row.get_value(j)?;
                row.set_value(j, retag(old, x));
                return Some(0);
            }
            let row = Rc::make_mut(row);
            // an untyped literal stored among `f64`s or `i64`s is one of them, also while the row holds only literals
            let x = match (x, plan.ty) {
                (Value::Float(f, FloatTy::Lit), Ty::Flt(FloatTy::F64)) => {
                    Value::Float(f, FloatTy::F64)
                }
                (Value::Int(k, IntTy::Lit), Ty::Int(IntTy::I64)) => Value::Int(k, IntTy::I64),
                (x, _) => x,
            };
            let x = retag(row.get_value(j)?, x);
            if keep {
                row.keep_types_for(&x);
            }
            row.set_value(j, x);
            // the door for raw writers (`packed_mut`): it drops the unpacked copy a reader may have made
            fill = row
                .packed_mut()
                .and_then(|p| writable(p, plan.ty))
                .map(|(ptr, len)| {
                    (
                        n,
                        i,
                        GridRow {
                            ptr,
                            read: len,
                            write: len,
                        },
                    )
                });
            Some(0)
        })
    };
    // SAFETY: as in `grid_get`.
    let ctx = unsafe { &mut *c };
    if moved || fill.is_none() {
        // the other tables, and a packed view of the row, may name storage this store replaced
        ctx.clear_grids();
        ctx.views = Default::default();
    }
    if let (Some((n, i, row)), 0, false) =
        (fill, ctx.fail, unsafe { (*ctx.it).fast_off("gridrow") })
    {
        enter(&mut ctx.grids, plan, n, i, row);
    }
    r
}

/// The elements of a row packed with exactly type `want`: a store in place keeps the packing's tag.
fn writable(p: &mut Packed, want: Ty) -> Option<(i64, i64)> {
    Some(match (p, want) {
        (Packed::Bool(v), Ty::Bool) => (v.as_mut_ptr() as i64, v.len() as i64),
        (Packed::Int(v, t), Ty::Int(w)) if *t == w => (v.as_mut_ptr() as i64, v.len() as i64),
        (Packed::Float(v, t), Ty::Flt(w)) if *t == w => (v.as_mut_ptr() as i64, v.len() as i64),
        _ => return None,
    })
}

/// `v[i][j]` being lowered: the vector's grid and the two indexes.
pub(super) struct Cell {
    grid: usize,
    pub(super) ty: Ty,
    i: Val,
    j: Val,
}

impl Lo<'_, '_> {
    /// The place `v[i][j]` of the vector of vectors in `slot`.
    pub(super) fn grid_cell(&mut self, slot: usize, ty: Ty, i: Val, j: Val) -> Cell {
        let grid = match self.grids.iter().position(|g| g.slot == slot && g.ty == ty) {
            Some(k) => k,
            None => {
                let idx = self.grids.len();
                self.grids.push(Box::new(GridPlan { slot, ty, idx }));
                idx
            }
        };
        Cell { grid, ty, i, j }
    }

    /// The element's address, when the row is in the table and both indexes are in range (`write`: of what may be
    /// written): then `fast` runs, otherwise `slow` calls the helper. Both give the element's bits.
    fn grid_access(
        &mut self,
        at: &Cell,
        write: bool,
        fast: impl FnOnce(&mut Self, V) -> V,
        slow: impl FnOnce(&mut Self) -> V,
    ) -> V {
        let size = view_elem(at.ty).filter(|_| at.grid < GRIDS && !self.it.fast_off("gridview"));
        let Some(size) = size else { return slow(self) };
        let flags = MemFlags::trusted();
        let view = rt::GRID_AT + (at.grid * std::mem::size_of::<GridView>()) as i32;
        let (row_b, fast_b, slow_b, join) = (
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
        );
        let out = self.b.append_block_param(join, types::I64);
        // unsigned: a negative index is out of range, and an empty table has no row in range
        let rows = self.b.ins().load(
            types::I64,
            flags,
            self.ctx,
            view + std::mem::offset_of!(GridView, len) as i32,
        );
        let hit = self.b.ins().icmp(IntCC::UnsignedLessThan, at.i.v, rows);
        self.b.ins().brif(hit, row_b, &[], slow_b, &[]);
        self.b.switch_to_block(row_b);
        self.b.seal_block(row_b);
        let tbl = self.b.ins().load(
            types::I64,
            flags,
            self.ctx,
            view + std::mem::offset_of!(GridView, tbl) as i32,
        );
        let off = self
            .b
            .ins()
            .imul_imm(at.i.v, std::mem::size_of::<GridRow>() as i64);
        let row = self.b.ins().iadd(tbl, off);
        let len = if write {
            std::mem::offset_of!(GridRow, write)
        } else {
            std::mem::offset_of!(GridRow, read)
        };
        let n = self.b.ins().load(types::I64, flags, row, len as i32);
        // test-only mutant `gridbound` (debug builds): the last element of a row counts as out of its range by one
        let j = if mutant(self.it, "gridbound") {
            self.b.ins().iadd_imm(at.j.v, -1)
        } else {
            at.j.v
        };
        let hit = self.b.ins().icmp(IntCC::UnsignedLessThan, j, n);
        self.b.ins().brif(hit, fast_b, &[], slow_b, &[]);
        self.b.switch_to_block(fast_b);
        self.b.seal_block(fast_b);
        let ptr = self.b.ins().load(
            types::I64,
            flags,
            row,
            std::mem::offset_of!(GridRow, ptr) as i32,
        );
        let off = self.b.ins().imul_imm(j, size);
        let addr = self.b.ins().iadd(ptr, off);
        let x = fast(self, addr);
        self.count_hit(rt::GRID_HITS);
        self.b.ins().jump(join, &[x.into()]);
        self.b.switch_to_block(slow_b);
        self.b.seal_block(slow_b);
        let y = slow(self);
        self.b.ins().jump(join, &[y.into()]);
        self.b.switch_to_block(join);
        self.b.seal_block(join);
        out
    }

    /// The helper arguments that name the cell: the grid, then each index and its type.
    fn grid_args(&mut self, at: &Cell) -> [V; 5] {
        let plan = &*self.grids[at.grid] as *const GridPlan as i64;
        let (it, jt) = (super::kinds::code(at.i.ty), super::kinds::code(at.j.ty));
        [self.k(plan), at.i.v, self.k(it), at.j.v, self.k(jt)]
    }

    /// Read the cell (its bits).
    pub(super) fn grid_load(&mut self, at: &Cell) -> V {
        let args = self.grid_args(at);
        let byte = at.ty == Ty::Bool;
        self.grid_access(
            at,
            false,
            move |lo, addr| {
                let flags = MemFlags::trusted();
                if byte {
                    lo.b.ins().uload8(types::I64, flags, addr, 0)
                } else {
                    lo.b.ins().load(types::I64, flags, addr, 0)
                }
            },
            |lo| {
                lo.call(
                    "grid_get",
                    grid_get as *const () as usize,
                    &args,
                    false,
                    true,
                )
            },
        )
    }

    /// Store `x`. In place goes what the walker's `retag` makes of it, which is known here: the row holds elements of
    /// the unit's type. The helper gets `x` itself and looks at the element it replaces.
    pub(super) fn grid_store(&mut self, at: &Cell, x: Val) -> Option<()> {
        let [plan, i, it, j, jt] = self.grid_args(at);
        let xt = super::kinds::code(x.ty);
        let (bits, xt) = (self.to_bits(x.v, x.ty), self.k(xt));
        let args = [plan, i, it, j, jt, bits, xt];
        let slow = move |lo: &mut Self| {
            lo.call(
                "grid_set",
                grid_set as *const () as usize,
                &args,
                false,
                true,
            )
        };
        let y = self.retag(at.ty, x)?;
        if y.ty != at.ty {
            slow(self);
            return Some(());
        }
        let cell = self.to_bits(y.v, y.ty);
        let byte = at.ty == Ty::Bool;
        self.grid_access(
            at,
            true,
            move |lo, addr| {
                let flags = MemFlags::trusted();
                if byte {
                    lo.b.ins().istore8(flags, cell, addr, 0);
                } else {
                    lo.b.ins().store(flags, cell, addr, 0);
                }
                cell
            },
            slow,
        );
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> GridRow {
        GridRow {
            ptr: 8,
            read: 2,
            write: 2,
        }
    }

    #[test]
    fn a_grid_past_the_last_table_enters_nothing() {
        let mut g = Grids::default();
        let past = GridPlan {
            slot: 0,
            ty: Ty::Flt(FloatTy::F64),
            idx: GRIDS,
        };
        enter(&mut g, &past, 4, 1, row());
        assert_eq!(g.filled, 0);
        assert_eq!(g.credit, 0);
        assert!(g.views.iter().all(|v| v.len == 0) && g.tbls.iter().all(|t| t.is_empty()));
    }

    #[test]
    fn the_last_table_still_takes_a_row() {
        let mut g = Grids::default();
        let last = GridPlan {
            slot: 0,
            ty: Ty::Flt(FloatTy::F64),
            idx: GRIDS - 1,
        };
        enter(&mut g, &last, 4, 1, row());
        assert_eq!(g.filled, 1);
        assert_eq!(g.views[GRIDS - 1].len, 4);
        assert_eq!(g.tbls[GRIDS - 1][1].read, 2);
    }
}
