---
status: accepted
last_verified: a6a1b64ec
---
# ADR-0051: A trait method writes `self` to be an instance method; without `self` it is an associated function

- **Status:** Accepted (owner decision, 2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0043](0043-trait-receiver-contract.md) (a trait's declared receiver is the contract of every
  implementation), [ADR-0030](0030-interpreter-rejects-what-rustc-rejects.md) (interpreter == compiled),
  [ADR-0001](0001-ownership-truth.md) (who decides ownership), WJ0225 (`src/check/local_mut/assoc_receiver.rs`).

## Context

A trait method could be written without `self` and still be an instance method: the compiler gave it a receiver, taken
from the bodies of its implementations. The only trait methods without a receiver were the ones whose return type was
`Self` or the trait's own name. So `fn label() -> string` in a trait was emitted as `fn label(&self) -> String`, and
`Widget::label()` failed in the compiled build (rustc E0061) while the interpreter printed the result. Whether a
trait method was static depended on its return type, a property that says nothing about the receiver.

## Decision

A trait method is an instance method if and only if its declaration has a `self` parameter (`self`, `&self`,
`&mut self`). A trait method with no `self` parameter is an associated function, as in Rust, whatever it returns and
whatever its body mentions:

- the trait, every implementation and every default body are emitted without a receiver;
- it is called as `Type::m(..)`, `Self::m(..)` and `T::m(..)`; the interpreter refuses `value.m()` on it with WJ0225;
- an implementation or default body of it that declares `self`, mentions `self`, or reads a field of its type by its
  bare name is the error WJ0225, which names the method and says to write `self` on the trait's method.

An implementation of an instance method may still omit `self` and take the receiver its trait declares (ADR-0043).
Methods outside a trait implementation are not affected: an inherent method keeps its inferred receiver.

The receiver is decided from the declaration alone. The `-> Self` / trait-name rule and the default receiver for a
trait method without `self` are removed.

## Consequences

- Trait declarations that relied on an omitted `self` write it: `fn draw(self)`, `fn update(self, dt: f32)`. The
  receiver's strength (`&self` or `&mut self`) is still inferred from the implementations when `self` is written bare.
- Code outside this repository with trait methods written without `self` that are called on a value must add `self`
  to those declarations; `wj check` reports the implementation side with WJ0225 and the interpreter reports the call.
- W0016 (a bodiless trait method must write its receiver) is unchanged.
