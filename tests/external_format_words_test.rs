// consumes: src/parser/ast/arg_attrs.rs, src/ir/effect_facts/manifest.rs
//! Words of a format the compiler reads (`@arg` options, keys of `[capabilities]`) are parsed in one place. A word it does
//! not know is refused, with the known ones; it is never passed on.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::path::Path;
use std::process::Command;

fn wj(args: &[&str], dir: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run wj");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

fn project(capabilities: &str, main: &str) -> Scratch {
    let root = Scratch::new("format_words");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let manifest = format!("[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n{capabilities}\n");
    std::fs::write(root.join("wj.toml"), manifest).unwrap();
    std::fs::write(root.join("src/main.wj"), main).unwrap();
    root
}

fn with_options(options: &str) -> String {
    format!("struct Args {{\n    @arg({options})\n    input: string,\n}}\n\nfn main() {{\n    println(\"ran\")\n}}\n")
}

const CHECK: &[&str] = &["check", "."];
const RUN: &[&str] = &["run", "--interpret", "."];
const BUILD: &[&str] = &["build", ".", "--no-cargo", "-o", "out"];

/// Each of `commands` refuses the project, with every one of `needles` in what it prints.
fn refused(p: &Scratch, commands: &[&[&str]], needles: &[&str]) {
    for args in commands {
        let (code, out) = wj(args, p);
        assert_ne!(code, 0, "wj {args:?} accepted it:\n{out}");
        for needle in needles {
            assert!(
                out.contains(needle),
                "wj {args:?} does not say `{needle}`:\n{out}"
            );
        }
    }
}

/// `@arg({options})`, wrong at its first word, is refused at that word in every engine.
fn arg_refused(options: &str, needles: &[&str]) {
    let p = project("", &with_options(options));
    refused(&p, &[CHECK, RUN, BUILD], needles);
    refused(&p, &[CHECK, RUN], &["main.wj:2:10"]);
    refused(&p, &[BUILD], &["line 2, column 10"]);
}

#[test]
fn an_unknown_arg_option_is_refused_with_the_known_ones() {
    arg_refused(
        "shrot: 'i', help: \"Input\"",
        &[
            "Unknown `@arg` option `shrot`, did you mean `short`?",
            "known: short, long, default_value, help,",
        ],
    );
}

/// `@arg("Input")` names no option; it used to be written out as `#[arg( = "Input")]`.
#[test]
fn an_arg_option_without_a_name_is_refused() {
    arg_refused(
        "\"Input\"",
        &["`@arg` options are written `name: value` (known: short,"],
    );
}

/// Every option goes out as it is written, the four common ones like any other.
#[test]
fn known_arg_options_are_written_out_in_order() {
    let options = "short: 'i', long: \"input\", value_name: \"FILE\", default_value: \"-\", required: false, help: \"Input\"";
    let p = project("", &with_options(options));
    let (code, out) = wj(BUILD, &p);
    assert_eq!(code, 0, "{out}");
    let rust = std::fs::read_to_string(p.join("out/main.rs")).unwrap();
    let attribute = "#[arg(short = 'i', long = \"input\", value_name = \"FILE\", default_value = \"-\", required = false, help = \"Input\")]";
    assert!(rust.contains(attribute), "{rust}");
}

/// A `[capabilities]` table with a word it does not know.
fn grant_refused(table: &str, needles: &[&str]) {
    let main = "fn main() {\n    println(\"ran\")\n}\n";
    let p = project(&format!("[capabilities]\n{table}"), main);
    refused(&p, &[CHECK, RUN], needles);
}

#[test]
fn an_unknown_denied_effect_is_refused_with_the_known_ones() {
    grant_refused(
        "deny = [\"net.conect\"]",
        &["deny: unknown effect `net.conect` (known: fs.read, fs.write, net.connect,"],
    );
}

#[test]
fn an_unknown_capabilities_key_is_refused_with_the_known_ones() {
    grant_refused(
        "denny = [\"time\"]",
        &[
            "unknown key `denny` (known: fs.read,",
            "effects, deny, dependencies)",
        ],
    );
}
