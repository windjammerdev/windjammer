//! Shadow mode validation for the IR pipeline.
//!
//! Runs the IR pipeline alongside legacy codegen and compares decisions.
//! Discrepancies between the solver-based IR and the heuristic-based analyzer
//! are logged as warnings (or errors with `--ir-shadow-validate`).
//!
//! This catches solver bugs before the codegen cutover (WP5).

use crate::analyzer::{AnalyzedFunction, OwnershipMode, SignatureRegistry};
use crate::ir::formal_predicates::is_windjammer_text_type;
use crate::ir::node::parser_type_to_base_type;
use crate::ir::pipeline::{IrModule, IrPipeline};
use crate::ir::safety_type::{BaseType, OwnedType};
use crate::parser::Type;

/// A discrepancy between IR solver results and legacy analyzer decisions.
#[derive(Debug, Clone)]
pub struct ShadowDiscrepancy {
    pub function: String,
    pub category: DiscrepancyCategory,
    pub param_name: Option<String>,
    pub ir_value: String,
    pub analyzer_value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiscrepancyCategory {
    Ownership,
    Type,
    StrRefOptimization,
}

impl std::fmt::Display for ShadowDiscrepancy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let param = self
            .param_name
            .as_deref()
            .map(|n| format!(" param '{}'", n))
            .unwrap_or_default();
        write!(
            f,
            "[IR shadow] {}{}: {:?} mismatch: IR={}, analyzer={}",
            self.function, param, self.category, self.ir_value, self.analyzer_value
        )
    }
}

/// Result of shadow validation.
#[derive(Debug)]
pub struct ShadowValidationResult {
    pub discrepancies: Vec<ShadowDiscrepancy>,
    pub functions_checked: usize,
    pub params_checked: usize,
}

impl ShadowValidationResult {
    pub fn is_clean(&self) -> bool {
        self.discrepancies.is_empty()
    }
}

/// Log shadow discrepancies; return an error when `strict` is set (from `CompilerConfig`).
pub fn finish_shadow_validation(
    result: &ShadowValidationResult,
    strict: bool,
) -> Result<(), String> {
    for d in &result.discrepancies {
        if strict {
            crate::neprintln!("error: {}", d);
        } else {
            crate::neprintln!("warning: {}", d);
        }
    }

    if strict && !result.is_clean() {
        return Err(format!(
            "IR shadow validation failed: {} discrepancy(ies) across {} function(s)",
            result.discrepancies.len(),
            result.functions_checked
        ));
    }

    Ok(())
}

/// Run shadow validation: compare IR solver results against legacy analyzer.
pub fn validate_shadow(
    analyzed: &[AnalyzedFunction],
    registry: &SignatureRegistry,
) -> ShadowValidationResult {
    let mut pipeline = IrPipeline::new();
    let module = pipeline.lower_to_ir(analyzed, registry, None);

    validate_shadow_module(&module, analyzed)
}

/// Compare a pre-computed IR module against legacy analyzer decisions.
pub fn validate_shadow_module(
    module: &IrModule,
    analyzed: &[AnalyzedFunction],
) -> ShadowValidationResult {
    compare_ir_to_analyzer(module, analyzed)
}

/// Run shadow validation across multiple files in library mode.
pub fn validate_shadow_multi_file(
    files: &[(&str, &[AnalyzedFunction])],
    registry: &SignatureRegistry,
) -> ShadowValidationResult {
    let mut pipeline = IrPipeline::new();
    let module_set = pipeline.lower_multi_file_to_ir(files, registry);

    let mut combined = ShadowValidationResult {
        discrepancies: Vec::new(),
        functions_checked: 0,
        params_checked: 0,
    };

    for (file_module, &(_, analyzed)) in module_set.files.iter().zip(files.iter()) {
        let result = compare_ir_to_analyzer(&file_module.module, analyzed);
        combined.discrepancies.extend(result.discrepancies);
        combined.functions_checked += result.functions_checked;
        combined.params_checked += result.params_checked;
    }

    combined
}

/// Do the solver and the analyzer pass a parameter the same way? One the solver left open says nothing against the
/// analyzer.
fn same_ownership(solved: &OwnedType, analyzed: OwnershipMode) -> bool {
    match solved {
        OwnedType::Inferred => true,
        OwnedType::Owned => analyzed == OwnershipMode::Owned,
        OwnedType::Ref(_) => analyzed == OwnershipMode::Borrowed,
        OwnedType::MutRef(_) => analyzed == OwnershipMode::MutBorrowed,
        // the analyzer has no mode for it
        OwnedType::Copy => false,
    }
}

/// The type both sides mean. The analyzer writes a lent text formal as `&str`, and a callee's `&str` formal gives the
/// solver that spelling too; elsewhere the IR keeps `string` and records the lending on its own axis. That axis is compared
/// by ownership and `str_ref`, so it is not a type discrepancy as well.
fn compared_type(ty: &BaseType) -> BaseType {
    match ty {
        BaseType::Custom(name) if is_windjammer_text_type(&Type::Custom(name.clone())) => {
            BaseType::String
        }
        other => other.clone(),
    }
}

/// Compare an IR module's decisions against the original analyzed functions.
fn compare_ir_to_analyzer(
    module: &IrModule,
    analyzed: &[AnalyzedFunction],
) -> ShadowValidationResult {
    let mut discrepancies = Vec::new();
    let mut params_checked = 0usize;

    for (ir_fn, af) in module.functions.iter().zip(analyzed.iter()) {
        let fn_name = &ir_fn.name;

        // Compare ownership per parameter
        for (param_name, analyzer_mode) in &af.inferred_ownership {
            params_checked += 1;

            if let Some(ir_safety_type) = ir_fn.param_types.get(param_name) {
                let ir_ownership = &ir_safety_type.ownership;
                if !same_ownership(ir_ownership, *analyzer_mode) {
                    // the words the report prints, nothing more
                    let analyzer_owned_type = match analyzer_mode {
                        OwnershipMode::Owned => "Owned",
                        OwnershipMode::Borrowed => "Ref",
                        OwnershipMode::MutBorrowed => "MutRef",
                    };
                    let ir_ownership_str = match ir_ownership {
                        OwnedType::Owned => "Owned",
                        OwnedType::Ref(_) => "Ref",
                        OwnedType::MutRef(_) => "MutRef",
                        OwnedType::Copy => "Copy",
                        OwnedType::Inferred => "Inferred",
                    };
                    discrepancies.push(ShadowDiscrepancy {
                        function: fn_name.clone(),
                        category: DiscrepancyCategory::Ownership,
                        param_name: Some(param_name.clone()),
                        ir_value: ir_ownership_str.to_string(),
                        analyzer_value: analyzer_owned_type.to_string(),
                    });
                }
            }
        }

        // Compare types per parameter
        for (idx, param_decl) in af.decl.parameters.iter().enumerate() {
            let param_name = &param_decl.name;

            let analyzer_type = compared_type(&parser_type_to_base_type(
                af.inferred_param_types
                    .get(idx)
                    .unwrap_or(&param_decl.type_),
            ));

            if let Some(ir_safety_type) = ir_fn.param_types.get(param_name) {
                let ir_type = compared_type(&ir_safety_type.base);

                if ir_type != BaseType::Inferred
                    && analyzer_type != BaseType::Inferred
                    && ir_type != analyzer_type
                {
                    discrepancies.push(ShadowDiscrepancy {
                        function: fn_name.clone(),
                        category: DiscrepancyCategory::Type,
                        param_name: Some(param_name.clone()),
                        ir_value: format!("{:?}", ir_type),
                        analyzer_value: format!("{:?}", analyzer_type),
                    });
                }
            }
        }

        // Compare str_ref optimizations
        for param_name in &af.str_ref_optimizable_params {
            if !ir_fn.str_ref_params.contains(param_name) {
                discrepancies.push(ShadowDiscrepancy {
                    function: fn_name.clone(),
                    category: DiscrepancyCategory::StrRefOptimization,
                    param_name: Some(param_name.clone()),
                    ir_value: "not str_ref".to_string(),
                    analyzer_value: "str_ref_optimizable".to_string(),
                });
            }
        }
        for param_name in &ir_fn.str_ref_params {
            if !af.str_ref_optimizable_params.contains(param_name) {
                discrepancies.push(ShadowDiscrepancy {
                    function: fn_name.clone(),
                    category: DiscrepancyCategory::StrRefOptimization,
                    param_name: Some(param_name.clone()),
                    ir_value: "str_ref".to_string(),
                    analyzer_value: "not str_ref_optimizable".to_string(),
                });
            }
        }
    }

    ShadowValidationResult {
        discrepancies,
        functions_checked: module.functions.len(),
        params_checked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze_and_validate(source: &str) -> ShadowValidationResult {
        let mut lexer = crate::lexer::Lexer::new(source);
        let tokens = lexer.tokenize_with_locations();
        let parser = Box::leak(Box::new(crate::parser::Parser::new(tokens)));
        let program = Box::leak(Box::new(parser.parse().expect("parse")));
        let mut analyzer = crate::analyzer::Analyzer::new();
        let (analyzed, registry, _) = analyzer.analyze_program(program).expect("analyze");
        validate_shadow(&analyzed, &registry)
    }

    fn analyzed_and_ir(source: &str) -> (&'static [AnalyzedFunction<'static>], IrModule) {
        let tokens = crate::lexer::Lexer::new(source).tokenize_with_locations();
        let parser = Box::leak(Box::new(crate::parser::Parser::new(tokens)));
        let program = Box::leak(Box::new(parser.parse().expect("parse")));
        let mut analyzer = crate::analyzer::Analyzer::new();
        let (analyzed, registry, _) = analyzer.analyze_program(program).expect("analyze");
        let analyzed: &'static [AnalyzedFunction<'static>] = Box::leak(analyzed.into_boxed_slice());
        let module = IrPipeline::new().lower_to_ir(analyzed, &registry, None);
        (analyzed, module)
    }

    #[test]
    fn test_shadow_simple_function_clean() {
        let result = analyze_and_validate("pub fn add(x: i32, y: i32) -> i32 { x }");
        // The IR bridges from the same analyzer data, so there should be no discrepancies
        // on simple functions where ownership matches
        assert!(
            result.functions_checked >= 1,
            "should check at least 1 function"
        );
    }

    /// Each axis still reports: a parameter whose IR type is another type, and a text the two sides lend differently.
    #[test]
    fn a_type_and_a_text_lending_that_differ_are_reported() {
        let mut lexer =
            crate::lexer::Lexer::new("fn f(n: i32, msg: string) { println(\"${n} ${msg}\") }");
        let tokens = lexer.tokenize_with_locations();
        let parser = Box::leak(Box::new(crate::parser::Parser::new(tokens)));
        let program = Box::leak(Box::new(parser.parse().expect("parse")));
        let mut analyzer = crate::analyzer::Analyzer::new();
        let (analyzed, registry, _) = analyzer.analyze_program(program).expect("analyze");
        let mut module = IrPipeline::new().lower_to_ir(&analyzed, &registry, None);
        assert!(validate_shadow_module(&module, &analyzed).is_clean());

        let f = &mut module.functions[0];
        f.param_types.get_mut("n").expect("n").base = BaseType::String;
        assert!(f.str_ref_params.remove("msg"), "msg is lent as &str");
        let found: Vec<_> = validate_shadow_module(&module, &analyzed)
            .discrepancies
            .into_iter()
            .map(|d| (d.category, d.param_name.unwrap_or_default()))
            .collect();
        assert_eq!(
            found,
            vec![
                (DiscrepancyCategory::Type, "n".to_string()),
                (DiscrepancyCategory::StrRefOptimization, "msg".to_string()),
            ]
        );
    }

    /// Every solver answer against every analyzer mode. The pairs are the enums' own variants, so what the report calls
    /// them decides nothing.
    #[test]
    fn ownership_is_compared_by_variant() {
        use crate::ir::safety_type::Region;
        let modes = [
            OwnershipMode::Owned,
            OwnershipMode::Borrowed,
            OwnershipMode::MutBorrowed,
        ];
        let table = [
            (OwnedType::Inferred, [true, true, true]),
            (OwnedType::Owned, [true, false, false]),
            (OwnedType::Ref(Region::fresh(1)), [false, true, false]),
            (OwnedType::MutRef(Region::fresh(1)), [false, false, true]),
            (OwnedType::Copy, [false, false, false]),
        ];
        for (solved, agrees) in &table {
            for (mode, want) in modes.iter().zip(agrees) {
                assert_eq!(same_ownership(solved, *mode), *want, "{solved:?} {mode:?}");
            }
        }
    }

    /// An ownership that differs is reported in the words it always was; one the solver left open is not reported.
    #[test]
    fn an_ownership_that_differs_is_reported_and_an_open_one_is_not() {
        use crate::ir::safety_type::Region;
        let (analyzed, mut module) = analyzed_and_ir("fn f(msg: string) { println(\"${msg}\") }");
        let own = |module: &mut IrModule, o: OwnedType| {
            module.functions[0]
                .param_types
                .get_mut("msg")
                .expect("msg")
                .ownership = o;
        };
        own(&mut module, OwnedType::Inferred);
        assert!(validate_shadow_module(&module, analyzed).is_clean());
        own(&mut module, OwnedType::MutRef(Region::fresh(1)));
        let found = validate_shadow_module(&module, analyzed).discrepancies;
        assert_eq!(
            found.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
            ["[IR shadow] f param 'msg': Ownership mismatch: IR=MutRef, analyzer=Ref"]
        );
    }

    /// A lent text means the type its declaration gives, so its `&str` is no discrepancy; another IR type is one.
    #[test]
    fn a_lent_text_means_its_declared_type() {
        let (analyzed, mut module) = analyzed_and_ir("fn f(msg: string) { println(\"${msg}\") }");
        let written = parser_type_to_base_type(&analyzed[0].inferred_param_types[0]);
        assert_ne!(written, BaseType::String, "the analyzer writes msg as &str");
        // the solver may hold the declared type or the one the analyzer writes for the loan
        for agreeing in [BaseType::String, written] {
            module.functions[0]
                .param_types
                .get_mut("msg")
                .expect("msg")
                .base = agreeing;
            assert!(validate_shadow_module(&module, analyzed).is_clean());
        }
        module.functions[0]
            .param_types
            .get_mut("msg")
            .expect("msg")
            .base = BaseType::I64;
        let found = validate_shadow_module(&module, analyzed).discrepancies;
        assert_eq!(
            found.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
            ["[IR shadow] f param 'msg': Type mismatch: IR=I64, analyzer=String"]
        );
    }

    #[test]
    fn test_shadow_empty_function() {
        let result = analyze_and_validate("pub fn noop() {}");
        assert_eq!(result.functions_checked, 1);
        assert_eq!(result.params_checked, 0);
        assert!(result.is_clean());
    }

    #[test]
    fn test_shadow_multiple_functions() {
        let source = r#"
pub fn a(x: i32) -> i32 { x }
pub fn b(s: string) {}
"#;
        let result = analyze_and_validate(source);
        assert_eq!(result.functions_checked, 2);
        assert!(result.params_checked >= 2);
    }

    #[test]
    fn test_shadow_multi_file() {
        let source_a = "pub fn compute(x: i32) -> i32 { x }";
        let source_b = "pub fn display(name: string) {}";

        let mut lexer_a = crate::lexer::Lexer::new(source_a);
        let toks_a = lexer_a.tokenize_with_locations();
        let mut parser_a = crate::parser::Parser::new(toks_a);
        let prog_a = parser_a.parse().expect("parse a");
        let prog_a: &'static _ = Box::leak(Box::new(prog_a));

        let mut lexer_b = crate::lexer::Lexer::new(source_b);
        let toks_b = lexer_b.tokenize_with_locations();
        let mut parser_b = crate::parser::Parser::new(toks_b);
        let prog_b = parser_b.parse().expect("parse b");
        let prog_b: &'static _ = Box::leak(Box::new(prog_b));

        let mut analyzer = crate::analyzer::Analyzer::new();
        let (analyzed_a, reg_a, _) = analyzer.analyze_program(prog_a).expect("analyze a");
        let mut analyzer_b = crate::analyzer::Analyzer::new();
        let (analyzed_b, _, _) = analyzer_b.analyze_program(prog_b).expect("analyze b");

        let files: Vec<(&str, &[AnalyzedFunction])> =
            vec![("a.wj", &analyzed_a), ("b.wj", &analyzed_b)];
        let result = validate_shadow_multi_file(&files, &reg_a);

        assert!(result.functions_checked >= 2);
        assert!(result.params_checked >= 2);
    }

    #[test]
    fn test_shadow_str_ref_consistency() {
        let result = analyze_and_validate("pub fn greet(name: string) { println!(\"{}\", name) }");
        assert_eq!(result.functions_checked, 1);
        // str_ref should be consistent between IR and analyzer since IR copies the same data
        let str_ref_discreps: Vec<_> = result
            .discrepancies
            .iter()
            .filter(|d| d.category == DiscrepancyCategory::StrRefOptimization)
            .collect();
        assert!(
            str_ref_discreps.is_empty(),
            "str_ref should be consistent: {:?}",
            str_ref_discreps
        );
    }
}
