//! Functions `std/` declares that only a compiled program can run (`std/dialog`, `std/storage`, `std/net`, the engine
//! entry points of `std/fs` and `std/process`, `random::random`).
//!
//! A refusal is explicit and total: it stops the run with `unsupported`, which makes `wj run` take the compiled path
//! (ADR-0022), and the message names the interpreter-side alternative.

use super::*;
use crate::interpreter::error::unsupported;

#[rustfmt::skip]
macro_rules! refuse {
    ($r:ident, $name:literal, $why:literal) => {
        $r.func($name, |_, _| Err(unsupported(concat!("`std::", $name, "`: ", $why, "; run it compiled (`wj run --compiled`)"))));
    };
}

#[rustfmt::skip] // one line a function
pub fn register(r: &mut Registry) {
    refuse!(r, "random::random", "`random<T>()` needs the result type; use `random::range`, `random::float` or `random::bool`");
    refuse!(r, "dialog::open_file", "dialogs need a display");
    refuse!(r, "dialog::open_directory", "dialogs need a display");
    refuse!(r, "dialog::save_file", "dialogs need a display");
    refuse!(r, "dialog::show_message", "dialogs need a display");
    refuse!(r, "dialog::show_confirm", "dialogs need a display");
    for_storage(r);
    refuse!(r, "net::get", "the engine HTTP client is not interpreted; use `std::http::get`");
    refuse!(r, "net::get_async", "the engine HTTP client is not interpreted; use `std::http::get`");
    refuse!(r, "net::post", "the engine HTTP client is not interpreted; use `std::http::post`");
    refuse!(r, "net::post_async", "the engine HTTP client is not interpreted; use `std::http::post`");
    refuse!(r, "net::download", "downloads are not interpreted; use `std::http::get` and `std::fs::write`");
    refuse!(r, "net::upload", "uploads are not interpreted; use `std::http::post`");
    refuse!(r, "process::execute", "the engine process API is not interpreted; use `std::process::run_with_args` or `process::command`");
    refuse!(r, "process::spawn", "the engine process API is not interpreted; use `std::subprocess`");
    refuse!(r, "fs::read_file", "the engine file API is not interpreted; use `std::fs::read_to_string`");
    refuse!(r, "fs::write_file", "the engine file API is not interpreted; use `std::fs::write`");
    refuse!(r, "fs::list_directory", "the engine file API is not interpreted; use `std::fs::read_dir`");
    refuse!(r, "fs::create_directory", "the engine file API is not interpreted; use `std::fs::create_dir_all`");
    refuse!(r, "fs::delete_file", "the engine file API is not interpreted; use `std::fs::remove_file`");
    refuse!(r, "fs::file_exists", "the engine file API is not interpreted; use `std::fs::exists`");
}

/// `std::storage`: a key-value store with backends and TTLs that only the compiled runtime provides.
#[rustfmt::skip] // one line a function
fn for_storage(r: &mut Registry) {
    refuse!(r, "storage::get", "the storage API is not interpreted");
    refuse!(r, "storage::set", "the storage API is not interpreted");
    refuse!(r, "storage::has", "the storage API is not interpreted");
    refuse!(r, "storage::keys", "the storage API is not interpreted");
    refuse!(r, "storage::remove", "the storage API is not interpreted");
    refuse!(r, "storage::clear", "the storage API is not interpreted");
    refuse!(r, "storage::get_bytes", "the storage API is not interpreted");
    refuse!(r, "storage::set_bytes", "the storage API is not interpreted");
    refuse!(r, "storage::get_json", "the storage API is not interpreted");
    refuse!(r, "storage::set_json", "the storage API is not interpreted");
    refuse!(r, "storage::get_with_ttl", "the storage API is not interpreted");
    refuse!(r, "storage::set_with_ttl", "the storage API is not interpreted");
    refuse!(r, "storage::get_with_backend", "the storage API is not interpreted");
    refuse!(r, "storage::set_with_backend", "the storage API is not interpreted");
    refuse!(r, "storage::keys_with_backend", "the storage API is not interpreted");
    refuse!(r, "storage::remove_with_backend", "the storage API is not interpreted");
    refuse!(r, "storage::clear_with_backend", "the storage API is not interpreted");
}
