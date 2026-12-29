//! `v[i].f` through a row view (`rows.rs`): machine code checks the view's key and the bound and
//! reads or writes the field's payload itself; otherwise it calls the helper as before, then lets
//! `row_build` build the view for the next access. Where the cell is depends on how the plan holds the elements
//! (`RowPlan::layout`): in a packed row, or in the field array the view's table names.

use super::kinds::{mutant, Shape, Ty};
use super::lower::{cty, Lo, Mode, Val};
use super::rows::{self, row_field, row_key, RowPlan, RowView, ROWS};
use super::rt;
use crate::interpreter::int::IntTy;
use crate::interpreter::value::FloatTy;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, InstBuilder, MemFlags, Type as CTy, Value as V};

/// A field machine code reaches through a row view.
pub(super) struct Row<'s> {
    pub(super) slot: usize,
    pub(super) shape: &'s Shape,
    pub(super) hint: usize,
    pub(super) ty: Ty,
    /// The index when it is an identifier bound to a loop variable: (variable id, name).
    pub(super) index: Option<(usize, &'static str)>,
    /// `v[i].a.f`: `a`'s position in `shape.nested` (`hint` and `ty` are then `f`'s, in that struct).
    pub(super) nest: Option<usize>,
}

impl Row<'_> {
    /// Bytes of table per element, and the offset in them of the entry holding the field array this row reads.
    fn entry(&self) -> (i64, i32) {
        (
            8 * RowPlan::stride(self.shape),
            self.nest.map_or(0, |j| 8 * (1 + j as i32)),
        )
    }
}

/// A cell machine code loads or stores: an address, an offset from it, and whether it is a packed row's (the bare value)
/// or a boxed field's (the walker's `Value`: a float's 64 bits, an f32's carrier, an integer's `i128`).
#[derive(Clone, Copy)]
pub(super) struct At {
    base: V,
    off: i32,
    packed: bool,
}

impl Lo<'_, '_> {
    /// Can `x` (of type `xt`) be stored into `row` in place (the walker's `retag` keeps the field's type)? The cell takes
    /// `x`'s bits, except an open literal stored into an `f32` field, which `retag` rounds (`row_cell`).
    pub(super) fn row_store_ok(&self, row: &Row, xt: Ty) -> bool {
        self.row_ok(row)
            && match row.ty {
                t if t == xt => true,
                Ty::Flt(FloatTy::F64) => matches!(xt, Ty::Flt(FloatTy::F64 | FloatTy::Lit)),
                Ty::Flt(FloatTy::F32) => matches!(xt, Ty::Flt(FloatTy::F32 | FloatTy::Lit)),
                Ty::Int(IntTy::I64) => matches!(xt, Ty::Int(IntTy::I64 | IntTy::Lit)),
                _ => false,
            }
    }

    /// Does machine code read `row` through a view?
    pub(super) fn row_ok(&self, row: &Row) -> bool {
        (row_field(row.ty) || self.row_packed(row.shape))
            && !self.it.fast_off("rowview")
            && row
                .nest
                .is_none_or(|j| j < 64 && !self.it.fast_off("nestview"))
    }

    /// Does a view of such elements work on packed rows (`rowpack.rs`)? `nofast-rowpack` (debug builds): never.
    pub(super) fn row_packed(&self, shape: &Shape) -> bool {
        !self.it.fast_off("rowpack") && shape.layout().is_some()
    }

    /// The bytes per row and the cell's offset in it, when the view of `row` works on packed rows.
    fn row_cell_at(&self, row: &Row) -> Option<(i64, i32)> {
        if !self.row_packed(row.shape) {
            return None;
        }
        let l = row.shape.layout()?;
        let c = match row.nest {
            Some(j) => l.cell(row.shape.nested.get(j)?.0, Some(row.hint)),
            None => l.cell(row.hint, None),
        }?;
        Some((l.stride() as i64, c.at as i32))
    }

    /// The address of element `i` of a view: its packed row, or its field array's (read from table `tbl`).
    pub(super) fn row_element(&mut self, shape: &Shape, tbl: V, i: V) -> V {
        match shape.layout().filter(|_| self.row_packed(shape)) {
            Some(l) => {
                let k = self.b.ins().imul_imm(i, l.stride() as i64);
                self.b.ins().iadd(tbl, k)
            }
            None => {
                let k = self.b.ins().imul_imm(i, 8 * RowPlan::stride(shape));
                let entry = self.b.ins().iadd(tbl, k);
                self.b.ins().load(types::I64, MemFlags::trusted(), entry, 0)
            }
        }
    }

    /// The cell of `row` in the element at `elem` (`row_element`; a nested row of a table view reads its own entry).
    pub(super) fn row_at(&mut self, row: &Row, tbl: V, i: V, elem: Option<V>) -> At {
        if let Some((_, at)) = self.row_cell_at(row) {
            let base = elem.unwrap_or_else(|| self.row_element(row.shape, tbl, i));
            return At {
                base,
                off: at,
                packed: true,
            };
        }
        let base = match elem.filter(|_| row.nest.is_none()) {
            Some(fields) => fields,
            None => {
                let (step, entry_off) = row.entry();
                let k = self.b.ins().imul_imm(i, step);
                let entry = self.b.ins().iadd(tbl, k);
                self.b
                    .ins()
                    .load(types::I64, MemFlags::trusted(), entry, entry_off)
            }
        };
        let lay = rows::layout();
        let off = row.hint as i64 * lay.stride
            + if matches!(row.ty, Ty::Flt(_)) {
                lay.float
            } else {
                lay.int
            };
        At {
            base,
            off: off as i32,
            packed: false,
        }
    }

    /// The plan's index of the view shape for `row`, which its code is about to use: a nested row's struct field is
    /// one the view must validate.
    pub(super) fn row_plan(&mut self, row: &Row) -> usize {
        let idx = self.row_shape(row.slot, row.shape);
        if let Some(j) = row.nest {
            self.row_shapes[idx].1.used |= 1 << j;
        }
        idx
    }

    /// The plan's index of the view shape for `slot`.
    pub(super) fn row_shape(&mut self, slot: usize, shape: &Shape) -> usize {
        match self
            .row_shapes
            .iter()
            .position(|(s, p)| *s == slot && p.shape == *shape)
        {
            Some(i) => i,
            None => {
                let layout = shape.layout().filter(|_| self.row_packed(shape)).cloned();
                self.row_shapes.push((
                    slot,
                    Box::new(RowPlan {
                        shape: shape.clone(),
                        used: 0,
                        layout,
                        writes: false,
                    }),
                ));
                self.row_shapes.len() - 1
            }
        }
    }

    /// Branch on the view: in the fast block `fast` works on the cell; `slow` runs the helper, after which the view is
    /// built. Returns the value of type `ty` both paths give (`load`: the value read).
    /// `guard`: a condition the fast block also needs (a stored f32 value is no signalling NaN); without it the access is
    /// the slow one, and a fast copy, which has none, leaves the loop.
    fn row_access(
        &mut self,
        row: &Row,
        i: &Val,
        ty: CTy,
        guard: Option<V>,
        fast: impl FnOnce(&mut Self, At) -> Option<V>,
        slow: impl FnOnce(&mut Self) -> Option<V>,
    ) -> Option<V> {
        match self.mode {
            Mode::Fast => {
                if let Some(g) = guard {
                    let bad = self.b.ins().icmp_imm(IntCC::Equal, g, 0);
                    self.bail_if(bad);
                }
                return self.row_access_fast(row, i, fast);
            }
            Mode::Analyze => self.note_row(row),
            _ => {}
        }
        let idx = self.row_plan(row);
        let shape_at = &*self.row_shapes[idx].1 as *const RowPlan as i64;
        let at = rt::ROW_AT + (row.slot % ROWS * std::mem::size_of::<RowView>()) as i32;
        let flags = MemFlags::trusted();
        let key = self.b.ins().load(types::I64, flags, self.ctx, at);
        let len = self.b.ins().load(types::I64, flags, self.ctx, at + 8);
        let same = self.b.ins().icmp_imm(IntCC::Equal, key, row_key(row.slot, idx));
        // unsigned: a negative index is out of bounds
        let inside = self.b.ins().icmp(IntCC::UnsignedLessThan, i.v, len);
        let hit = self.b.ins().band(same, inside);
        let hit = match guard {
            Some(g) => self.b.ins().band(hit, g),
            None => hit,
        };
        let (fb, sb, join) = (
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
        );
        let out = self.b.declare_var(ty);
        self.b.ins().brif(hit, fb, &[], sb, &[]);
        self.b.switch_to_block(fb);
        self.b.seal_block(fb);
        let tbl = self.b.ins().load(types::I64, flags, self.ctx, at + 16);
        let cell = self.row_at(row, tbl, i.v, None);
        let n = self.b.ins().load(types::I64, flags, self.ctx, rt::ROW_HITS);
        let n = self.b.ins().iadd_imm(n, 1);
        self.b.ins().store(flags, n, self.ctx, rt::ROW_HITS);
        let r = fast(self, cell)?;
        self.b.def_var(out, r);
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(sb);
        self.b.seal_block(sb);
        let was = std::mem::replace(&mut self.in_row_slow, true);
        let r = slow(self);
        let a = [row.slot as i64, shape_at, idx as i64].map(|c| self.b.ins().iconst(types::I64, c));
        self.call("row_build", rows::row_build as *const () as usize, &a, false, false);
        self.in_row_slow = was;
        let r = r?;
        self.b.def_var(out, r);
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(join);
        self.b.seal_block(join);
        Some(self.b.use_var(out))
    }

    /// Read `row`'s field of element `i`; `slow` calls the helper (its encoding).
    pub(super) fn row_load(
        &mut self,
        row: &Row,
        i: &Val,
        slow: impl FnOnce(&mut Self) -> Option<V>,
    ) -> Option<V> {
        let ty = row.ty;
        // test-only mutant `f32rowwidth` (debug builds): an f32 cell read at the other width (a packed row's four bytes
        // as part of eight, a boxed field's 8-byte carrier as four)
        let wrong = ty == Ty::Flt(FloatTy::F32) && mutant(self.it, "f32rowwidth");
        let fast = move |lo: &mut Self, c: At| {
            let flags = MemFlags::trusted();
            Some(match ty {
                Ty::Flt(FloatTy::F32) if c.packed != wrong => {
                    let off = if c.packed { c.off } else { c.off & !3 };
                    lo.b.ins().load(types::F32, flags, c.base, off)
                }
                // a boxed cell of a view holds a carrier that is an f32 and no signalling NaN (`rows::fill`)
                Ty::Flt(FloatTy::F32) => {
                    let d = lo.b.ins().load(types::F64, flags, c.base, c.off & !7);
                    lo.b.ins().fdemote(types::F32, d)
                }
                ty => lo.b.ins().load(cty(ty), flags, c.base, c.off),
            })
        };
        self.row_access(row, i, cty(ty), None, fast, |lo| {
            let r = slow(lo)?;
            Some(lo.from_bits(r, ty))
        })
    }

    /// Store `x` into `row`'s field of element `i` as the walker's `=` leaves it (`retag`: an open literal takes the
    /// field's type, rounded for an f32 field); `slow` calls the helper.
    pub(super) fn row_store(
        &mut self,
        row: &Row,
        i: &Val,
        x: Val,
        slow: impl FnOnce(&mut Self),
    ) -> Option<()> {
        let idx = self.row_plan(row);
        self.row_shapes[idx].1.writes = true;
        let ty = row.ty;
        let packed = self.row_packed(row.shape);
        let f32 = ty == Ty::Flt(FloatTy::F32);
        self.f32ops |= f32;
        let v = if f32 && x.ty != ty {
            // test-only mutant `f32rowlit` (debug builds): the literal is not rounded to the nearest f32
            if mutant(self.it, "f32rowlit") {
                self.chopped(x.v)
            } else {
                self.b.ins().fdemote(types::F32, x.v)
            }
        } else {
            x.v
        };
        // A boxed cell is loaded through its view by the hardware narrowing, which quiets a signalling NaN: one goes in
        // through the helper, which drops the views (docs/design/interp-soundness/f32-cell-rounded.md). Test-only mutant
        // `f32cellstore` (debug builds): stored unchecked.
        let guard = (f32 && !packed && x.ty == ty && !x.r32 && !mutant(self.it, "f32cellstore"))
            .then(|| self.quiet32(x.v));
        // test-only mutant `f32rowwidth` (debug builds): an f32 cell written at the other width
        let wrong = f32 && mutant(self.it, "f32rowwidth");
        let fast = move |lo: &mut Self, c: At| {
            let flags = MemFlags::trusted();
            match ty {
                Ty::Flt(FloatTy::F32) if c.packed != wrong => {
                    lo.b.ins().store(flags, v, c.base, c.off);
                }
                Ty::Flt(FloatTy::F32) => {
                    let d = lo.b.ins().fpromote(types::F64, v);
                    lo.b.ins().store(flags, d, c.base, c.off & !7);
                }
                Ty::Int(_) if !c.packed => {
                    lo.b.ins().store(flags, v, c.base, c.off);
                    // the `i128` payload's high word: the sign
                    let hi = lo.b.ins().sshr_imm(v, 63);
                    lo.b.ins().store(flags, hi, c.base, c.off + 8);
                }
                _ => {
                    lo.b.ins().store(flags, v, c.base, c.off);
                }
            }
            Some(v)
        };
        self.row_access(row, i, cty(ty), guard, fast, |lo| {
            slow(lo);
            Some(v)
        })?;
        Some(())
    }
}
