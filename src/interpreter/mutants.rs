//! The test-only switches of `WJ_JIT_MUTANT` (`--jit-mutant`; debug builds only).
//!
//! The variable is a format of its own: words joined by `+`. A bare word is a [`Mutant`], one rule that is broken so a
//! differential test can show it would notice. `nofast-<path>` is a [`FastPath`] that is not taken, so the gate that
//! asserts each path fires can show the same. [`Mutants::parse`] is the only place that reads the words; the engine
//! asks `Interpreter::mutant` and `Interpreter::fast_off` by variant, so a switch nobody declared does not compile and
//! a word nobody declared does not run. The word of a switch is its variant in lower case (`InlWidth`: `inlwidth`).

use clap::ValueEnum;

/// What a word that switches a fast path off starts with.
const PATH_OFF: &str = "nofast-";

/// A rule of the interpreter that a debug build can break. What each one breaks is said where it is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum Mutant {
    BndAlias,
    BndBoxed,
    BndCond,
    BndDecl,
    BndDefs,
    BndGuard,
    BndHoist,
    BndLe,
    BndLen,
    BndMut,
    BndName,
    BndNnInit,
    BndNnp,
    BndOr,
    BndSlot,
    BndTop,
    BndWhite,
    Bounds,
    Box,
    CallKeepViews,
    CallNoMark,
    CallNoReload,
    CallNoSpill,
    CallSwallow,
    CellHitStale,
    DeferAgain,
    DeferEarly,
    DeferInl,
    DeferUnit,
    DivZero,
    DropKeptB,
    DropStore,
    F32Cast,
    F32CellF64,
    F32CellFill,
    F32CellSlow,
    F32CellStore,
    F32EndRound,
    F32LitCmp,
    F32Nearest,
    F32NoFold,
    F32NoRound,
    F32Operand,
    F32RowLit,
    F32RowWidth,
    Float,
    Format,
    ForMutBound,
    ForMutExit,
    ForMutFault,
    ForMutLocal,
    ForMutNest,
    ForMutOther,
    ForMutShadow,
    ForMutWhole,
    ForRefSnap,
    ForSnapRef,
    GpuAnyF64,
    GpuDropCompare,
    GpuNoE7,
    GpuNoVerify,
    GpuSpelling,
    ImplicitSelf,
    InlAliasOk,
    InlArgScope,
    InlDirty,
    InlEntry,
    InlF32As64,
    InlFieldCell,
    InlFieldPlace,
    InlMissingParam,
    InlNoCopyOut,
    InlParam,
    InlParamAlias,
    InlPlaceCell,
    InlPurePath,
    InlRet,
    InlRetFall,
    InlRetVal,
    InlShadow,
    InlStructField,
    InlWidth,
    Int,
    Iter,
    IterNative,
    Json,
    LetValPat,
    Map,
    MapGet,
    MapIns,
    MapLeanFound,
    Nan,
    NestCellFill,
    NestPath,
    NestShare,
    NestWrite,
    NoArgNames,
    Option,
    Overflow,
    OvfAlias,
    OvfBoxed,
    OvfDefs,
    OvfLe,
    OvfLen64,
    OvfLenAny,
    OvfLenMut,
    OvfLenName,
    OvfLenVec,
    OvfNxtCond,
    OvfNxtTop,
    OvfOr,
    OvfStep,
    OvfTop,
    OvfWidth,
    ParamAssign,
    PureGuard,
    PureMut,
    PureShadow,
    PureStore,
    Range,
    ReadViewShared,
    RefParamDeopt,
    RefWrite,
    Retag,
    ReuseSlot,
    RowShared,
    RowStale,
    Seq,
    StepInlNoRoom,
    String,
    SwitchPlumb,
    VbindAny,
    VecStale,
    ViewIdx,
    ViewReadIdx,
    WbSkip,
}

/// A fast path that a debug build can leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum FastPath {
    ArgCopy,
    BoundsElide,
    CallUnit,
    ClosureCopy,
    ClosureCreate,
    ClosureEnv,
    ClosureScope,
    CollectionArgs,
    F32CellRound,
    F32Units,
    Fmt,
    FnUnit,
    ForRef,
    ForWb,
    ForWbDirect,
    Hoist,
    Hoisted,
    HoistFail,
    InlArgExpr,
    Inline,
    InlinePure,
    InlMutParam,
    InlReturn,
    LeanPush,
    LenCmp,
    LenFast,
    LoopDefer,
    MapGet,
    MapIns,
    MapJit,
    MapLeanGet,
    MapLeanIns,
    MapLeanTyped,
    MatchVal,
    NestView,
    NextElide,
    OvfElide,
    Packed,
    PackedIdx,
    PackedRead,
    PackedStore,
    PlaceArgs,
    PushFlush,
    PushFmt,
    PushInl,
    PushStr,
    RowView,
    ScalarBail,
    ScalarPipe,
    StepInline,
    Unboxed,
    VbindHoist,
    VecResolve,
    VecRetag,
}

/// The switches of one run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mutants {
    broken: Vec<Mutant>,
    paths_off: Vec<FastPath>,
}

impl Mutants {
    /// The switches `text` names. A release build has none and takes any text; a debug build refuses a word that is
    /// no switch, since a test that misspells one would judge an unchanged run.
    pub fn parse(text: &str) -> Result<Mutants, String> {
        if cfg!(debug_assertions) {
            Mutants::read(text)
        } else {
            Ok(Mutants::default())
        }
    }

    fn read(text: &str) -> Result<Mutants, String> {
        let mut out = Mutants::default();
        for word in text.split('+') {
            match word.strip_prefix(PATH_OFF) {
                Some(path) => out.paths_off.push(switch(path, word)?),
                None => out.broken.push(switch(word, word)?),
            }
        }
        Ok(out)
    }

    pub(crate) fn breaks(&self, m: Mutant) -> bool {
        self.broken.contains(&m)
    }

    pub(crate) fn turns_off(&self, path: FastPath) -> bool {
        self.paths_off.contains(&path)
    }
}

/// The switch `name` of `T`, or an error that lists every word there is.
fn switch<T: ValueEnum>(name: &str, word: &str) -> Result<T, String> {
    T::from_str(name, false).map_err(|_| {
        format!(
            "unknown test switch `{word}` (known: {}, {PATH_OFF}<path> with a path of: {})",
            words::<Mutant>(),
            words::<FastPath>()
        )
    })
}

/// The words of `T`, in the order of its variants.
pub(crate) fn words<T: ValueEnum>() -> String {
    let words: Vec<String> = T::value_variants()
        .iter()
        .filter_map(|v| v.to_possible_value())
        .map(|v| v.get_name().to_string())
        .collect();
    words.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_list_of_words_is_the_switches_it_names() {
        let m = Mutants::read("inlwidth+f32cellf64+nofast-inline").unwrap();
        assert_eq!(m.broken, [Mutant::InlWidth, Mutant::F32CellF64]);
        assert_eq!(m.paths_off, [FastPath::Inline]);
        assert!(m.breaks(Mutant::InlWidth) && !m.breaks(Mutant::InlRet));
        assert!(m.turns_off(FastPath::Inline) && !m.turns_off(FastPath::Hoist));
    }

    /// `mapget` is both a rule and a path: the two never answer for each other.
    #[test]
    fn a_rule_and_a_path_of_the_same_name_are_two_switches() {
        let rule = Mutants::read("mapget").unwrap();
        assert!(rule.breaks(Mutant::MapGet) && !rule.turns_off(FastPath::MapGet));
        let path = Mutants::read("nofast-mapget").unwrap();
        assert!(!path.breaks(Mutant::MapGet) && path.turns_off(FastPath::MapGet));
    }

    #[test]
    fn an_unknown_word_is_refused_and_the_known_ones_are_listed() {
        for text in [
            "inlwidht",
            "nofast-inlin",
            "nofast-inlwidth",
            "InlWidth",
            "inlwidth+",
            "",
        ] {
            let e = Mutants::read(text).unwrap_err();
            for known in ["inlwidth", "pureshadow", "nofast-", "stepinline"] {
                assert!(e.contains(known), "{text}: {known} is not listed in: {e}");
            }
        }
        let e = Mutants::read("nan+nofast-nan").unwrap_err();
        assert!(e.starts_with("unknown test switch `nofast-nan`"), "{e}");
    }

    /// A release build ignores the variable whatever it says; a debug build reads it.
    #[test]
    fn only_a_debug_build_reads_the_words() {
        assert_eq!(
            Mutants::parse("nosuchswitch").is_err(),
            cfg!(debug_assertions)
        );
    }

    /// A switch that nothing asks breaks nothing, and a test that sets it would prove nothing.
    #[test]
    fn every_switch_is_asked_by_the_engine() {
        fn read(dir: &Path, out: &mut String) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    read(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("mutants.rs") {
                    out.push_str(&std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut code = String::new();
        read(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/interpreter"),
            &mut code,
        );
        let asked = |path: String| {
            code.match_indices(&path)
                .any(|(i, _)| !code[i + path.len()..].starts_with(|c: char| c.is_alphanumeric()))
        };
        let unasked: Vec<String> = Mutant::value_variants()
            .iter()
            .map(|m| format!("Mutant::{m:?}"))
            .chain(
                FastPath::value_variants()
                    .iter()
                    .map(|p| format!("FastPath::{p:?}")),
            )
            .filter(|path| !asked(path.clone()))
            .collect();
        assert!(unasked.is_empty(), "no code asks for {unasked:?}");
    }
}
