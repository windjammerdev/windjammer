//! `std::async` and `std::compute`: run on the interpreter's cooperative scheduler, one task after the other.

use super::*;

pub fn register(r: &mut Registry) {
    r.func("async::block_on", |it, a| {
        let f = arg(&a, 0, "block_on")?;
        it.await_value(f)
    });
    r.func("async::spawn", |_, a| arg(&a, 0, "spawn")); // `std/async.wj`: the stub returns its argument
    r.func("compute::num_workers", |_, _| {
        Ok(Value::Int(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1) as i128,
            IntTy::I64,
        ))
    });
    r.func("compute::parallel", |it, a| {
        let items = it.to_items(arg(&a, 0, "parallel")?)?;
        let f = arg(&a, 1, "parallel")?;
        let mut out = Vec::with_capacity(items.len());
        for x in items {
            out.push(it.call_value(&f, vec![x])?);
        }
        Ok(Value::vec(out))
    });
    r.func("compute::background", |it, a| {
        let f = arg(&a, 0, "background")?;
        it.call_value(&f, vec![]) // a finished future: `.await` of a plain value is the value
    });
    r.func("compute::join", |it, a| {
        let (fa, fb) = (arg(&a, 0, "join")?, arg(&a, 1, "join")?);
        let x = it.call_value(&fa, vec![])?;
        let y = it.call_value(&fb, vec![])?;
        Ok(Value::tuple(vec![x, y]))
    });
    r.func("compute::map_reduce", |it, a| {
        let items = it.to_items(arg(&a, 0, "map_reduce")?)?;
        let (m, red) = (arg(&a, 1, "map_reduce")?, arg(&a, 2, "map_reduce")?);
        let mut acc = arg(&a, 3, "map_reduce")?;
        for x in items {
            let mapped = it.call_value(&m, vec![x])?;
            acc = it.call_value(&red, vec![acc, mapped])?;
        }
        Ok(acc)
    });
}
