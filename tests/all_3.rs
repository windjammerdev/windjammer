//! Test shard 3 of 4: build.rs generates its module list (see `build_support/test_modules.rs`, which picks each
//! module's shard). No manual registration needed: a new `tests/*.rs` file lands in one of the shards.
//!
//! The shards replace ~800 separate test binaries, and four of them keep any one compile to a quarter of the suite.
//!
//! Run every shard:      cargo test --release --no-fail-fast --test 'all*'
//! Run one test/module:  cargo test --release --test 'all*' -- <filter>

#![allow(clippy::duplicate_mod)]

include!(concat!(env!("OUT_DIR"), "/all_3_tests_generated.rs"));
