//! Rust code generation modules
//!
//! This module contains the Rust code generator split into logical components:
//! - **generator**: Main CodeGenerator coordinator
//! - **expressions**: Expression generation
//! - **statements**: Statement generation  
//! - **items**: Top-level item generation (functions, structs, enums, etc.)
//! - **types**: Type conversion (Windjammer → Rust)
//! - **literals**: Literal expression generation (pure functions)
//! - **optimizations**: Optimization passes
//! - **helpers**: Utility functions
//! - **backend**: Backend trait implementation

pub mod aosoa_transform;
pub mod arm_string_analysis;
pub mod assignment_statement_generation;
pub mod assignment_target_type;
pub mod ast_utilities;
pub mod async_generation;
pub mod auto_super_type_imports;
pub mod backend;
pub mod binary_expression_generation;
mod binding_identity;
pub mod block_generation;
mod builtin_traits;
mod call_arg_owned_outer_formal;
pub mod call_expression_generation;
pub mod call_signature_resolution;
pub mod call_site_borrow;
mod called_tests;
mod callee_identity;
pub mod closure_escape;
pub mod closure_generation;
pub(crate) mod closure_signatures;
pub mod codegen_helpers;
pub mod collection_detection;
pub mod const_static_generation;
pub mod constant_folding;
pub mod copy_semantics;
mod crate_glob_functions;
pub mod data_structure_generation;
mod declared_type_scope;
pub mod defer_drop_generation;
pub mod defer_lowering;
pub mod demoted_text_params;
pub mod display_from_to_string;
pub mod durable_lowering;
mod element_borrow_conflict;
mod emitted_mut_slots;
pub mod enum_variant_table;
mod enumerable_lowering;
pub mod expression_generation;
pub mod expression_helpers;
mod expression_type_inference;
pub mod expression_utilities;
pub mod extension_trait_lowering;
pub mod float_type_utilities;
pub mod for_statement_generation;
pub mod formal_slot;
mod fq_std_path;
mod function_extern_generation;
mod function_formal_parameter_generation;
mod function_formal_parameter_post;
pub mod function_generation;
mod function_generation_body;
mod function_generation_forwarder_params;
mod function_generation_prepare;
mod function_generation_signature;
mod function_implicit_self_generation;
mod function_parameterized_tests_generation;
mod function_role;
mod function_self_helpers;
mod function_wrapping_generation;
pub mod generator;
pub mod generator_type_formatting;
pub mod helpers;
pub mod identifier_and_literal_generation;
pub mod if_statement_generation;
pub mod import_generation;
mod inline_module_items;
mod int_formal_scan_extra;
mod int_held_by_type;
mod int_promotion_type_inference;
pub mod intrinsic_lowering;
mod ir_call_site;
mod ir_cutover_config;
mod ir_cutover_test_api;
pub mod item_generation;
mod lazy_adapter_collect;
mod let_scope_lookup;
mod let_statement_context;
pub mod let_statement_generation;
pub mod list_literal_context;
pub mod literals;
pub mod loop_statement_generation;
pub mod macro_and_string_generation;
pub mod macro_conversion;
mod map_index_writes;
mod match_arm_tuple_slots;
mod match_binding_type_inference;
pub mod match_scrutinee_borrow;
pub mod match_statement_generation;
pub mod method_receiver_resolution;
pub mod method_signature;
mod move_at_last_use;
mod mut_scalar_args;
pub mod operator_generation;
pub mod operators;
pub mod optional_chain_lowering;
pub mod owned_string_tail_coercion;
mod param_shadow_scope;
pub mod pattern_analysis;
pub mod pattern_constants;
pub mod pattern_generation;
mod program_facts;
pub mod program_generation;
pub mod recursive_struct_layout;
pub mod return_statement_generation;
pub mod rust_coercion_rules;
mod same_crate_callee;
pub mod self_analysis;
mod self_field_get_call;
pub mod signature_promotion;
pub mod simd_transform;
mod slice_arg_to_vec;
pub mod solver_widths;
pub mod source_map_align;
pub mod statement_generation;
pub mod statement_mut_binding_scan;
mod std_callee;
mod std_item_names;
pub mod stdlib_method_signatures;
pub mod stdlib_signature_specialization;
pub mod stored_callables;
pub mod string_analysis;
pub mod string_utilities;
pub mod struct_field_coercion;
mod text_alias_let;
mod text_comparison_operands;
mod text_sum;
pub mod trait_derivation;
pub mod trait_owned_string_write_back;
pub mod type_analysis;
pub mod type_analysis_pure;
pub mod type_balancing;
mod type_balancing_fixups;
pub mod type_casting;
pub mod type_classification_utilities;
mod type_name_inference;
pub mod typed_lowering;
pub mod types;
pub mod untyped_let_value;
mod unused_runtime_imports;
mod usize_expression_type_inference;
pub mod variable_analysis;

// Re-export the main CodeGenerator for backward compatibility
pub use generator::CodeGenerator;
pub use generator::IrCutoverConfig;

// Re-export the backend
pub use backend::RustBackend;

// Re-export commonly used functions
pub use types::type_to_rust;
pub mod method_call_analyzer;
pub mod method_call_expression_generation;
pub mod runtime_signatures;
pub mod rust_stdlib_annotations;
pub mod stdlib_method_traits;

mod own_names;
