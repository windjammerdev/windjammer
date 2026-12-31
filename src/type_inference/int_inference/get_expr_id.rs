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

    /// Whether the parser locates `expr` at its own first token rather than at the token after it: a literal, and
    /// the `spawn`, `async`, `select` and `scope` forms, located at their keyword. Such a node shares its line and
    /// column with whatever expression ends just before it (`let y = n` then `7` on the next line: `n` and `7` both
    /// sit at the `7`), so the key tells the two apart by this bit.
    fn located_at_own_token(expr: &Expression<'_>) -> bool {
        matches!(
            expr,
            Expression::Literal { .. }
                | Expression::SpawnCall { .. }
                | Expression::AsyncCall { .. }
                | Expression::Select { .. }
                | Expression::Scope { .. }
        )
    }

    /// How many expressions nested in `expr` end at its last token (0 for a leaf). The parser locates a node at the
    /// token after it, so a node and the trailing operand it ends with share a line and column: `(a < b)` and `b`
    /// both sit at the `)`. Along such a chain the count strictly grows, so `(line, col, depth)` names one node
    /// among those located at the token after them. A node located at its own token has nothing nested at that
    /// token, so its depth is 0.
    fn trailing_depth(expr: &Expression<'_>) -> usize {
        let trailing = match expr {
            Expression::Binary { right, .. } => right,
            Expression::Unary { operand, .. } => operand,
            Expression::Range { end, .. } => end,
            Expression::Closure { body, .. } => body,
            _ => return 0,
        };
        1 + Self::trailing_depth(*trailing)
    }

    /// `(line, col, depth, located at its own token)` of the node that stands for `expr`'s integer class;
    /// `(0, 0, 0, false)` without a location.
    fn int_class_key(expr: &Expression<'_>) -> (usize, usize, usize, bool) {
        let class = Self::int_class_expr(expr);
        match class.location() {
            Some(loc) => (
                loc.line,
                loc.column,
                Self::trailing_depth(class),
                Self::located_at_own_token(class),
            ),
            None => (0, 0, 0, false),
        }
    }

    fn get_expr_id<'ast>(&mut self, expr: &Expression<'ast>) -> ExprId {
        let (line, col, depth, at_own_token) = Self::int_class_key(expr);

        let cache_key = (self.current_file_id, line, col, depth, at_own_token);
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
            at_own_token,
        };

        if line > 0 {
            self.expr_id_cache.insert(cache_key, expr_id);
        }

        expr_id
    }
}
