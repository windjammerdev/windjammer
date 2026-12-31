//! Return type / where-clause / brace and generated body for regular functions.

use crate::codegen::rust::codegen_helpers;
use crate::parser::*;

use super::std_item_names::module_brought_by;
use super::CodeGenerator;

impl<'ast> CodeGenerator<'ast> {
    pub(in crate::codegen::rust) fn append_regular_function_return_where_open_brace(
        &mut self,
        func: &FunctionDecl<'ast>,
        output: &mut String,
        needs_lifetime: bool,
    ) {
        if let Some(return_type) = &func.return_type {
            output.push_str(" -> ");
            if needs_lifetime {
                output.push_str(&crate::codegen::rust::types::type_to_rust_with_lifetime(
                    &return_type.map_names(&mut |n| self.spell_std_item(n)),
                ));
            } else {
                match return_type {
                    // A returned `fn(A) -> B` is usually a capturing closure; a Rust fn pointer cannot be one.
                    Type::FunctionPointer {
                        params,
                        return_type,
                    } if !func.is_extern => {
                        let closure = Type::ClosureTrait {
                            kind: "Fn".to_string(),
                            params: params.clone(),
                            return_type: return_type.clone(),
                            dynamic: false,
                        };
                        output.push_str(&self.type_to_rust(&closure));
                    }
                    _ => output.push_str(&self.type_to_rust(return_type)),
                }
            }
        }

        // Add where clause if present (impl-level + per-method inferred bounds).
        let mut where_clause = func.where_clause.clone();
        if self.current_impl_generic_type_params.len() == 1 {
            let inferred = codegen_helpers::infer_clone_where_bounds_for_function(
                func,
                &self.current_impl_generic_type_params,
            );
            if !inferred.is_empty() {
                where_clause = codegen_helpers::merge_where_clauses(where_clause, inferred);
            }
        }
        // A parameter typed with a type parameter of the `impl` (`fn same(&self, y: T) { y == x }`) needs the bound the
        // body uses, as a function's own type parameter does; the impl's own declared bounds are not repeated.
        if !self.in_trait_impl && !self.current_impl_generic_type_params.is_empty() {
            let impl_params: Vec<String> = self
                .current_impl_generic_type_params
                .iter()
                .filter(|p| !func.type_params.iter().any(|own| &own.name == *p))
                .cloned()
                .collect();
            let found = crate::inference::InferenceEngine::new()
                .infer_function_bounds_with(func, &impl_params);
            let on_impl = self.current_impl_declared_bounds.clone();
            let declared_bounds = |p: &str| -> Vec<&String> {
                on_impl
                    .iter()
                    .filter(|(n, _)| n == p)
                    .flat_map(|(_, b)| b.iter())
                    .collect()
            };
            let found = self.inferred_bounds_to_rust(&found, declared_bounds);
            let mut extra: Vec<(String, Vec<String>)> = Vec::new();
            for p in &impl_params {
                let declared = declared_bounds(p);
                let wanted: Vec<String> = found
                    .get_bounds(p)
                    .into_iter()
                    .filter(|b| {
                        !declared
                            .iter()
                            .any(|d| *d == b || crate::inference::bound_covers(d, b))
                    })
                    .collect();
                if !wanted.is_empty() {
                    for b in &wanted {
                        self.note_trait_use(b);
                    }
                    extra.push((p.clone(), wanted));
                }
            }
            if !extra.is_empty() {
                where_clause = codegen_helpers::merge_where_clauses(where_clause, extra);
            }
        }
        output.push_str(&self.where_clause_to_rust(&where_clause));

        output.push_str(" {\n");
        output.push_str(&self.idiom.function_scope_imports);
        self.indent_level += 1;
    }

    /// ADR-0021: the program's capability grant, installed before anything else in `main` runs. Present only when the
    /// compiler could not prove every sink call inside the grant (computed paths, hosts, names).
    pub(in crate::codegen::rust) fn capability_install_statement(&self, func: &FunctionDecl<'ast>) -> Option<String> {
        let install = self.config.capability_install.as_ref()?;
        // A method or a function of an inline module may be called `main` too; the program does not start there.
        let starts_the_program = !self.is_module
            && self.current_module_path.is_empty()
            && func.parent_type.is_none()
            && self.idiom.entry_function.as_ref() == Some(&func.name);
        starts_the_program.then(|| format!("{}{};\n", self.indent(), install))
    }

    /// Same, for a `main` that has wrapping decorators (`@timeout`, `@bench`, ...).
    pub(in crate::codegen::rust) fn push_capability_install(&self, func: &FunctionDecl<'ast>, output: &mut String) {
        if let Some(stmt) = self.capability_install_statement(func) {
            output.push_str(&stmt);
        }
    }

    pub(in crate::codegen::rust) fn append_regular_function_body_and_close(
        &mut self,
        func: &FunctionDecl<'ast>,
        output: &mut String,
    ) {
        // TDD: Generate function body with return optimization
        // Set flag to enable implicit return for last statement
        let old_in_function_body = self.in_function_body;
        self.in_function_body = true;
        let mut body_code = self.generate_block(&func.body);
        // ADR-0021: install the program's capability grant before anything else in `main` runs (only present when
        // the compiler could not prove every sink call inside the grant)
        if let Some(stmt) = self.capability_install_statement(func) {
            body_code = format!("{stmt}{body_code}");
        }
        self.in_function_body = old_in_function_body;
        if func.decorators.iter().any(|d| d.is(DecoratorKind::Durable)) {
            body_code = self.wrap_durable_body(func, body_code); // ADR-0021 E4b
        }

        // PHASE 6 OPTIMIZATION: Add defer drop logic before function returns
        // This defers heavy deallocations to a background thread for 10,000x speedup
        if !self.defer_drop_optimizations.is_empty() {
            body_code =
                self.wrap_with_defer_drop(body_code, &self.defer_drop_optimizations.clone());
        }

        output.push_str(&body_code);

        self.indent_level -= 1;
        output.push('}');
    }

    /// File-scope `use std::strings` is recorded before any body runs. An import
    /// inside a block is only in scope for that block, so call sites
    /// (`strings.len`) see the module and emit `strings::len`.
    pub(in crate::codegen::rust) fn enter_block_imports(
        &mut self,
        body: &[&Statement<'ast>],
    ) -> BlockImports {
        self.std_item_names.enter_block(body);
        let mut added_modules = Vec::new();
        let mut added_alias_keys = Vec::new();
        let mut added_roots = Vec::new();
        let mut outer_functions = Vec::new();
        let outer_names = self.enter_body_names(body);
        for stmt in body {
            let Statement::Use { path, alias, .. } = stmt else {
                continue;
            };
            if let Some(alias_name) = alias {
                let outer = self
                    .import_fn_alias_map
                    .insert(alias_name.clone(), path.join("::"));
                outer_functions.push((alias_name.clone(), outer));
                if !self.module_alias_map.contains_key(alias_name) {
                    if let Some(last) = path.last() {
                        self.module_alias_map
                            .insert(alias_name.clone(), last.clone());
                        added_alias_keys.push(alias_name.clone());
                    }
                }
            }
            if path.first().is_some_and(|p| p == "std") {
                if let Some(module) = module_brought_by(path, alias.as_deref()) {
                    if self.runtime_std_module_imports.insert(module.clone()) {
                        added_modules.push(module.clone());
                    }
                }
            } else if let Some(first) = path.first() {
                if !matches!(first.as_str(), "crate" | "super" | "self")
                    && self.imported_path_roots.insert(first.clone())
                {
                    added_roots.push(first.clone());
                }
            }
        }
        BlockImports {
            added_modules,
            added_alias_keys,
            added_roots,
            outer_functions,
            outer_names,
        }
    }

    pub(in crate::codegen::rust) fn leave_block_imports(&mut self, scope: BlockImports) {
        self.std_item_names.leave_block();
        for name in scope.added_modules {
            self.runtime_std_module_imports.remove(&name);
        }
        for name in scope.added_alias_keys {
            self.module_alias_map.remove(&name);
        }
        for name in scope.added_roots {
            self.imported_path_roots.remove(&name);
        }
        for (name, outer) in scope.outer_functions.into_iter().rev() {
            match outer {
                Some(function) => self.import_fn_alias_map.insert(name, function),
                None => self.import_fn_alias_map.remove(&name),
            };
        }
        self.leave_body_names(scope.outer_names);
    }
}

/// What the imports of a block added to the generator, to take back at its end.
pub(in crate::codegen::rust) struct BlockImports {
    added_modules: Vec<String>,
    added_alias_keys: Vec<String>,
    added_roots: Vec<String>,
    /// The functions the body's renaming imports hide, by the new name.
    outer_functions: Vec<(String, Option<String>)>,
    outer_names: super::own_names::BodyOwnNames,
}
