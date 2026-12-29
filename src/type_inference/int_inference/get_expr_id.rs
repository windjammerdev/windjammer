impl IntInference {
    /// The expression whose integer class `expr` belongs to. Most expressions are their own class; these
    /// take an operand's, by the shape of the AST alone:
    /// - a shift's value has its left operand's type, whatever the amount's width (`u64 >> u32` is a u64),
    ///   so an expected type pushed onto the shift reaches the left operand and never the amount;
    /// - arithmetic and bitwise operators (`+ - * / % & | ^`) have their operands' type; the class is the right
    ///   operand's, the one these operators have always shared (literals on the left follow it by propagation);
    /// - a unary operator (`-x`, `!x`, `&x`, `&mut x`, `*x`) keeps its operand's integer width;
    /// - `scope { .. }` has its body's value.
    ///
    /// Comparisons and `&&` / `||` are booleans and keep a class of their own, as do ranges and closures.
    fn int_class_expr<'a, 'ast>(expr: &'a Expression<'ast>) -> &'a Expression<'ast> {
        match expr {
            Expression::Binary {
                left,
                op: BinaryOp::Shl | BinaryOp::Shr,
                ..
            } => Self::int_class_expr(*left),
            Expression::Binary {
                right,
                op:
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Mod
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor,
                ..
            } => Self::int_class_expr(*right),
            Expression::Unary { operand, .. } => Self::int_class_expr(*operand),
            Expression::Scope { body, .. } => Self::int_class_expr(*body),
            _ => expr,
        }
    }

    /// How many expressions nested in `expr` end at its last token (0 for a leaf). The parser locates a node at the
    /// token after it, so a node and the trailing operand it ends with share a line and column: `(a < b)` and `b`
    /// both sit at the `)`. Along such a chain the count strictly grows, so `(line, col, depth)` names one node.
    fn trailing_depth(expr: &Expression<'_>) -> usize {
        let trailing = match expr {
            Expression::Binary { right, .. } => right,
            Expression::Unary { operand, .. } => operand,
            Expression::Range { end, .. } => end,
            Expression::Closure { body, .. } | Expression::Scope { body, .. } => body,
            Expression::AsyncCall { expr: inner, .. }
            | Expression::SpawnCall { expr: inner, .. } => inner,
            _ => return 0,
        };
        1 + Self::trailing_depth(*trailing)
    }

    /// `(line, col, depth)` of the node that stands for `expr`'s integer class; `(0, 0, 0)` without a location.
    fn int_class_key(expr: &Expression<'_>) -> (usize, usize, usize) {
        let class = Self::int_class_expr(expr);
        match class.location() {
            Some(loc) => (loc.line, loc.column, Self::trailing_depth(class)),
            None => (0, 0, 0),
        }
    }

    fn get_expr_id<'ast>(&mut self, expr: &Expression<'ast>) -> ExprId {
        let (line, col, depth) = Self::int_class_key(expr);

        let cache_key = (self.current_file_id, line, col, depth);
        if line > 0 {
            if let Some(&cached_id) = self.expr_id_cache.get(&cache_key) {
                return cached_id;
            }
        }

        let seq_id = self.next_seq_id;
        self.next_seq_id += 1;

        let expr_id = ExprId {
            seq_id,
            file_id: self.current_file_id,
            line,
            col,
            depth,
        };

        if line > 0 {
            self.expr_id_cache.insert(cache_key, expr_id);
        }

        expr_id
    }
}
