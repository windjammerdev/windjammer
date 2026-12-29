impl IntInference {
    pub fn get_int_type<'ast>(&self, expr: &Expression<'ast>) -> IntType {
        let (line, col, depth, at_own_token) = Self::int_class_key(expr);
        let file_id = Self::int_class_expr(expr)
            .location()
            .and_then(|loc| {
                self.file_name_to_id
                    .get(&loc.file.to_string_lossy().to_string())
                    .copied()
            })
            .unwrap_or(0);

        let cache_key = (file_id, line, col, depth, at_own_token);
        if let Some(&expr_id) = self.expr_id_cache.get(&cache_key) {
            if let Some(&int_ty) = self.inferred_types.get(&expr_id) {
                return int_ty;
            }
        }

        for (expr_id, int_ty) in &self.inferred_types {
            if expr_id.file_id == file_id
                && (
                    expr_id.line,
                    expr_id.col,
                    expr_id.depth,
                    expr_id.at_own_token,
                ) == (line, col, depth, at_own_token)
            {
                return *int_ty;
            }
        }

        IntType::Unknown
    }
}
