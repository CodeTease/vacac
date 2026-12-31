use super::*;

impl Parser {
    pub(super) fn parse_expression(&mut self, min_precedence: u8) -> Result<Expr, Diagnostic> {
        self.enter_nesting()?;
        let result = self.parse_expression_inner(min_precedence);
        self.leave_nesting();
        result
    }

    fn parse_expression_inner(&mut self, min_precedence: u8) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_prefix()?;
        loop {
            if self.at(&TokenKind::LBracket) {
                let span = Span::from(self.advance());
                let index = self.parse_nested_expression()?;
                self.consume(&TokenKind::RBracket, "`]` after array index")?;
                left = Expr::Index {
                    array: Box::new(left),
                    index: Box::new(index),
                    span,
                };
                continue;
            }
            if self.at(&TokenKind::Dot) {
                let span = Span::from(self.advance());
                let name = self.take_ident("field name after `.`")?;
                left = Expr::Field {
                    value: Box::new(left),
                    name,
                    span,
                };
                continue;
            }
            if self.at(&TokenKind::Question) {
                let span = Span::from(self.advance());
                left = Expr::Try {
                    value: Box::new(left),
                    span,
                };
                continue;
            }
            if self.at(&TokenKind::LParen) {
                let span = Span::from(self.advance());
                let args = self.parse_call_arguments()?;
                left = Expr::CallValue {
                    callee: Box::new(left),
                    args,
                    span,
                };
                continue;
            }
            let Some((op, precedence)) = self.binary_operator() else {
                break;
            };
            if precedence < min_precedence {
                break;
            }
            let operator = self.advance().clone();
            let right = self.parse_expression(precedence + 1)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span: Span::from(&operator),
            };
        }
        Ok(left)
    }

    /// Parse an expression directly before a block, such as an `if`/`while`/`for`
    /// header or a `match` scrutinee. A trailing `{` there starts the block, so
    /// struct-literal parsing is suppressed for the whole expression; otherwise
    /// `name { ... }` and `module::CONST { ... }` swallow the block brace.
    pub(super) fn parse_header_expression(&mut self) -> Result<Expr, Diagnostic> {
        let was_suppressed = self.suppress_struct_literal;
        self.suppress_struct_literal = true;
        let parsed = self.parse_expression(0);
        self.suppress_struct_literal = was_suppressed;
        parsed
    }

    /// Parse a delimited subexpression (call argument, grouped expression, array
    /// element, or index). A `{` in these positions cannot open the enclosing
    /// block, so struct literals stay allowed even during header parsing.
    fn parse_nested_expression(&mut self) -> Result<Expr, Diagnostic> {
        let was_suppressed = self.suppress_struct_literal;
        self.suppress_struct_literal = false;
        let parsed = self.parse_expression(0);
        self.suppress_struct_literal = was_suppressed;
        parsed
    }

    pub(super) fn parse_prefix(&mut self) -> Result<Expr, Diagnostic> {
        if self.at(&TokenKind::Await) {
            let start = self.advance().clone();
            return Ok(Expr::Await {
                value: Box::new(self.parse_expression(11)?),
                span: Span::from(&start),
            });
        }
        if self.at(&TokenKind::Async) {
            let start = self.advance().clone();
            self.consume(&TokenKind::Fn, "`fn` after `async`")?;
            return Err(Diagnostic::at(
                Span::from(&start).into(),
                "async lambdas are not supported; declare an `async fn` instead",
            ));
        }
        if self.at(&TokenKind::Less) {
            let start = self.advance().clone();
            self.type_list_depth += 1;
            let self_type = self.parse_type()?;
            self.consume(&TokenKind::As, "`as` in qualified trait call")?;
            let trait_ref = self.parse_trait_ref()?;
            self.close_type_list("the qualified trait call")?;
            self.consume(&TokenKind::DoubleColon, "`::` after qualified trait")?;
            let function_name = self.take_ident("trait function name")?;
            let type_arguments = if self.at(&TokenKind::DoubleColon)
                && matches!(&self.peek_n(1).kind, TokenKind::Less)
            {
                self.advance();
                self.advance();
                self.parse_type_arguments()?
            } else {
                Vec::new()
            };
            self.consume(&TokenKind::LParen, "`(` after trait function name")?;
            let args = self.parse_call_arguments()?;
            return Ok(Expr::TraitCall {
                trait_name: trait_ref.name,
                trait_arguments: trait_ref.type_arguments,
                self_type: Some(self_type),
                function_name,
                type_arguments,
                args,
                span: Span::from(&start),
            });
        }
        if self.at(&TokenKind::Minus) {
            let operator = self.advance().clone();
            return Ok(Expr::Unary {
                op: UnaryOp::Negate,
                value: Box::new(self.parse_expression(11)?),
                span: Span::from(&operator),
            });
        }
        if self.at(&TokenKind::Bang) {
            let operator = self.advance().clone();
            return Ok(Expr::Unary {
                op: UnaryOp::Not,
                value: Box::new(self.parse_expression(11)?),
                span: Span::from(&operator),
            });
        }
        if self.at(&TokenKind::Amp) {
            let operator = self.advance().clone();
            let raw_borrow = matches!(&self.peek().kind, TokenKind::Ident(name) if name == "raw")
                && (matches!(&self.peek_n(1).kind, TokenKind::Ident(name) if name == "mut")
                    || matches!(&self.peek_n(1).kind, TokenKind::Const));
            if raw_borrow {
                self.advance();
                let op = if matches!(&self.peek().kind, TokenKind::Ident(name) if name == "mut") {
                    self.advance();
                    UnaryOp::RawBorrowMut
                } else if self.take(&TokenKind::Const) {
                    UnaryOp::RawBorrowConst
                } else {
                    return Err(unexpected(self.peek(), "`const` or `mut` after `&raw`"));
                };
                return Ok(Expr::Unary {
                    op,
                    value: Box::new(self.parse_expression(11)?),
                    span: Span::from(&operator),
                });
            }
            let op = if matches!(&self.peek().kind, TokenKind::Ident(name) if name == "mut") {
                self.advance();
                UnaryOp::BorrowMut
            } else {
                UnaryOp::Borrow
            };
            return Ok(Expr::Unary {
                op,
                value: Box::new(self.parse_expression(11)?),
                span: Span::from(&operator),
            });
        }
        if self.at(&TokenKind::Star) {
            let operator = self.advance().clone();
            return Ok(Expr::Unary {
                op: UnaryOp::Dereference,
                value: Box::new(self.parse_expression(11)?),
                span: Span::from(&operator),
            });
        }
        if self.at(&TokenKind::Fn) {
            let start = self.advance().clone();
            self.consume(&TokenKind::LParen, "`(` after `fn` in lambda")?;
            let mut params = Vec::new();
            if !self.at(&TokenKind::RParen) {
                loop {
                    let name = self.take_ident("lambda parameter name")?;
                    let param_span = Span::from(self.previous());
                    self.consume(&TokenKind::Colon, "`:` after lambda parameter name")?;
                    let ty = self.parse_type()?;
                    params.push(Param {
                        name,
                        ty,
                        span: param_span,
                    });
                    if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.consume(&TokenKind::RParen, "`)` after lambda parameters")?;
            self.consume(&TokenKind::Arrow, "`->` after lambda parameters")?;
            let return_type = self.parse_type()?;
            let body = self.parse_block()?;
            return Ok(Expr::Lambda {
                params,
                return_type,
                body: Box::new(body),
                span: Span::from(&start),
            });
        }
        let mut token = self.advance().clone();
        let span = Span::from(&token);
        // `str` is a type keyword, but it is also a module name. Only treat it
        // as a path head, never as a bare identifier.
        if matches!(&token.kind, TokenKind::Str) && self.at(&TokenKind::DoubleColon) {
            token.kind = TokenKind::Ident("str".into());
        }
        match token.kind {
            TokenKind::Integer(n) => Ok(Expr::Integer(n, span)),
            TokenKind::Float32(n) => Ok(Expr::Float32(n, span)),
            TokenKind::Float(n) => Ok(Expr::Float(n, span)),
            TokenKind::True => Ok(Expr::Bool(true, span)),
            TokenKind::False => Ok(Expr::Bool(false, span)),
            TokenKind::StringLit(value) => Ok(Expr::String(value, span)),
            TokenKind::Null => {
                self.consume(&TokenKind::DoubleColon, "`::` after `null`")?;
                self.consume(&TokenKind::Less, "`<` after `null::`")?;
                self.type_list_depth += 1;
                let ty = self.parse_type()?;
                self.consume_type_greater()?;
                self.type_list_depth = self.type_list_depth.saturating_sub(1);
                if self.type_close_debt > 0 && self.type_list_depth == 0 {
                    self.type_close_debt = 0;
                    let close = self.previous();
                    let span = Span {
                        line: close.line,
                        column: close.column + 1,
                        end_column: close.end_column,
                        file: close.file,
                    };
                    return Err(Diagnostic::at(
                        span.into(),
                        "unexpected `>` after the null pointer type",
                    ));
                }
                self.consume(&TokenKind::LParen, "`(` after the null pointer type")?;
                self.consume(&TokenKind::RParen, "`)` after `null::<T>`")?;
                Ok(Expr::Null { ty, span })
            }
            TokenKind::LBracket => {
                let mut elements = Vec::new();
                if !self.at(&TokenKind::RBracket) {
                    loop {
                        elements.push(self.parse_nested_expression()?);
                        if !self.take(&TokenKind::Comma) {
                            break;
                        }
                        if self.at(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                self.consume(&TokenKind::RBracket, "`]` after array literal")?;
                Ok(Expr::Array(elements, span))
            }
            TokenKind::LParen => {
                if self.take(&TokenKind::RParen) {
                    return Ok(Expr::Unit(span));
                }
                let first = self.parse_nested_expression()?;
                if !self.take(&TokenKind::Comma) {
                    self.consume(&TokenKind::RParen, "`)` after grouped expression")?;
                    return Ok(first);
                }
                let mut elements = vec![first];
                if !self.at(&TokenKind::RParen) {
                    loop {
                        elements.push(self.parse_nested_expression()?);
                        if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                self.consume(&TokenKind::RParen, "`)` after tuple expression")?;
                Ok(Expr::Tuple(elements, span))
            }
            TokenKind::If => {
                let condition = self.parse_header_expression()?;
                let then_block = self.parse_block()?;
                self.consume(&TokenKind::Else, "`else` in an `if` expression")?;
                let else_block = self.parse_block()?;
                Ok(Expr::If {
                    condition: Box::new(condition),
                    then_block: Box::new(then_block),
                    else_block: Box::new(else_block),
                    span,
                })
            }
            TokenKind::Match => self.parse_match(span),
            TokenKind::Loop => Ok(Expr::Loop {
                body: Box::new(self.parse_block()?),
                span,
            }),
            TokenKind::Ident(first) => {
                let mut path = vec![first];
                while self.at(&TokenKind::DoubleColon)
                    && matches!(&self.peek_n(1).kind, TokenKind::Ident(_) | TokenKind::Str)
                {
                    self.advance();
                    path.push(self.take_path_segment("name after `::`")?);
                }
                let mut type_arguments = if self.at(&TokenKind::DoubleColon)
                    && matches!(&self.peek_n(1).kind, TokenKind::Less)
                {
                    self.advance();
                    self.advance();
                    self.parse_type_arguments()?
                } else {
                    Vec::new()
                };
                let type_arguments_before_path =
                    !type_arguments.is_empty() && self.at(&TokenKind::DoubleColon);
                if self.at(&TokenKind::DoubleColon) {
                    self.advance();
                    path.push(self.take_path_segment("name after `::`")?);
                }
                let name = path.join("::");
                if (path.len() >= 2 || !type_arguments.is_empty()) && self.take(&TokenKind::LParen)
                {
                    let mut args = Vec::new();
                    if !self.at(&TokenKind::RParen) {
                        loop {
                            args.push(self.parse_nested_expression()?);
                            if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    self.consume(&TokenKind::RParen, "`)`")?;
                    return Ok(Expr::Call {
                        name,
                        type_arguments,
                        args,
                        type_arguments_before_path,
                        span,
                    });
                }
                if path.len() >= 2
                    && type_arguments.is_empty()
                    && !self.suppress_struct_literal
                    && self.at(&TokenKind::LBrace)
                {
                    let type_name = path.last().expect("path has at least two segments");
                    let enum_name = path
                        .get(path.len() - 2)
                        .expect("path has at least two segments");
                    if self.enum_names.contains(enum_name)
                        && !self.struct_names.contains(type_name)
                        && !self.module_names.contains(enum_name)
                        && !self.import_names.contains(enum_name)
                    {
                        let variant_name = path.pop().expect("path has multiple segments");
                        return Ok(Expr::Variant {
                            enum_name: path.join("::"),
                            type_arguments: Vec::new(),
                            variant_name,
                            payload: None,
                            span,
                        });
                    }
                    self.advance();
                    let mut fields = Vec::new();
                    if !self.at(&TokenKind::RBrace) {
                        loop {
                            let field_token = self.peek().clone();
                            let field_name = self.take_ident("field name")?;
                            self.consume(&TokenKind::Colon, "`:` after field name")?;
                            let value = self.parse_expression(0)?;
                            fields.push((field_name, value, Span::from(&field_token)));
                            if !self.take(&TokenKind::Comma) {
                                break;
                            }
                            if self.at(&TokenKind::RBrace) {
                                break;
                            }
                        }
                    }
                    self.consume(&TokenKind::RBrace, "`}` after struct initializer")?;
                    return Ok(Expr::Struct {
                        name,
                        type_arguments,
                        fields,
                        span,
                    });
                }
                if !self.suppress_struct_literal
                    && (path.len() >= 2
                        || self
                            .struct_names
                            .contains(path.last().expect("path is non-empty"))
                        || self
                            .import_names
                            .contains(path.last().expect("path is non-empty")))
                    && self.at(&TokenKind::Less)
                    && self.generic_struct_literal_ahead()
                {
                    self.advance();
                    type_arguments = self.parse_type_arguments()?;
                    if !self.at(&TokenKind::LBrace) {
                        return Err(unexpected(
                            self.peek(),
                            "`{` after generic struct type arguments",
                        ));
                    }
                    self.advance();
                    let mut fields = Vec::new();
                    if !self.at(&TokenKind::RBrace) {
                        loop {
                            let field_token = self.peek().clone();
                            let field_name = self.take_ident("field name")?;
                            self.consume(&TokenKind::Colon, "`:` after field name")?;
                            let value = self.parse_expression(0)?;
                            fields.push((field_name, value, Span::from(&field_token)));
                            if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RBrace) {
                                break;
                            }
                        }
                    }
                    self.consume(&TokenKind::RBrace, "`}` after struct initializer")?;
                    return Ok(Expr::Struct {
                        name,
                        type_arguments,
                        fields,
                        span,
                    });
                }
                let enum_prefix = path
                    .get(path.len().saturating_sub(2))
                    .expect("path is non-empty")
                    .clone();
                // An imported or declared module may shadow a bare prelude enum
                // prefix, but explicit type arguments and qualified paths still
                // name the enum variant. Keep `Option::value()` on its
                // value-path branch.
                let shadowed_prefix = (self.import_names.contains(&enum_prefix)
                    || self.module_names.contains(&enum_prefix))
                    && path.first().is_some_and(|first| first == &enum_prefix)
                    && type_arguments.is_empty();
                if path.len() >= 2 && self.enum_names.contains(&enum_prefix) && !shadowed_prefix {
                    let variant_name = path.pop().expect("path has multiple segments");
                    let enum_name = path.join("::");
                    let payload = if self.take(&TokenKind::LParen) {
                        let mut values = Vec::new();
                        if !self.at(&TokenKind::RParen) {
                            loop {
                                values.push(self.parse_nested_expression()?);
                                if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                                    break;
                                }
                            }
                        } else {
                            return Err(unexpected(self.peek(), "at least one enum payload value"));
                        }
                        self.consume(&TokenKind::RParen, "`)` after enum payload")?;
                        Some(values)
                    } else {
                        None
                    };
                    Ok(Expr::Variant {
                        enum_name,
                        type_arguments,
                        variant_name,
                        payload,
                        span,
                    })
                } else if path.len() >= 2 {
                    Ok(Expr::Variable(name, span, type_arguments))
                } else if !self.suppress_struct_literal
                    && (self.struct_names.contains(&name) || self.import_names.contains(&name))
                    && self.at(&TokenKind::LBrace)
                {
                    self.advance();
                    let mut fields = Vec::new();
                    if !self.at(&TokenKind::RBrace) {
                        loop {
                            let field_token = self.peek().clone();
                            let field_name = self.take_ident("field name")?;
                            self.consume(&TokenKind::Colon, "`:` after field name")?;
                            let value = self.parse_expression(0)?;
                            fields.push((field_name, value, Span::from(&field_token)));
                            if !self.take(&TokenKind::Comma) {
                                break;
                            }
                            if self.at(&TokenKind::RBrace) {
                                break;
                            }
                        }
                    }
                    self.consume(&TokenKind::RBrace, "`}` after struct initializer")?;
                    Ok(Expr::Struct {
                        name,
                        type_arguments,
                        fields,
                        span,
                    })
                } else if self.take(&TokenKind::LParen) {
                    let mut args = Vec::new();
                    if !self.at(&TokenKind::RParen) {
                        loop {
                            args.push(self.parse_nested_expression()?);
                            if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                                break;
                            }
                        }
                    }
                    self.consume(&TokenKind::RParen, "`)`")?;
                    Ok(Expr::Call {
                        name,
                        type_arguments,
                        args,
                        type_arguments_before_path: false,
                        span,
                    })
                } else {
                    Ok(Expr::Variable(name, span, type_arguments))
                }
            }
            _ => Err(unexpected(&token, "expression")),
        }
    }

    fn parse_type_arguments(&mut self) -> Result<Vec<Type>, Diagnostic> {
        let mut arguments = Vec::new();
        if self.at(&TokenKind::Greater) || self.at(&TokenKind::ShiftRight) {
            return Err(unexpected(
                self.peek(),
                "at least one generic type argument",
            ));
        }
        self.type_list_depth += 1;
        loop {
            arguments.push(self.parse_type()?);
            if self.type_close_debt > 0 {
                break;
            }
            if !self.take(&TokenKind::Comma) {
                break;
            }
        }
        self.close_type_list("the generic type arguments")?;
        Ok(arguments)
    }

    fn parse_call_arguments(&mut self) -> Result<Vec<Expr>, Diagnostic> {
        let mut args = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                args.push(self.parse_nested_expression()?);
                if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.consume(&TokenKind::RParen, "`)` after call arguments")?;
        Ok(args)
    }

    fn generic_struct_literal_ahead(&self) -> bool {
        let mut depth = 0usize;
        let mut brackets = 0usize;
        let mut parentheses = 0usize;
        for (offset, token) in self.tokens[self.current..].iter().enumerate() {
            match token.kind {
                TokenKind::Less => depth += 1,
                TokenKind::Greater => {
                    let Some(next_depth) = depth.checked_sub(1) else {
                        return false;
                    };
                    depth = next_depth;
                    if depth == 0 {
                        return brackets == 0
                            && parentheses == 0
                            && self
                                .tokens
                                .get(self.current + offset + 1)
                                .is_some_and(|next| matches!(next.kind, TokenKind::LBrace));
                    }
                }
                TokenKind::ShiftRight => {
                    let next_depth = if depth >= 2 {
                        depth - 2
                    } else {
                        let Some(remaining) = depth.checked_sub(1) else {
                            return false;
                        };
                        remaining
                    };
                    depth = next_depth;
                    if depth == 0 {
                        return brackets == 0
                            && parentheses == 0
                            && self
                                .tokens
                                .get(self.current + offset + 1)
                                .is_some_and(|next| matches!(next.kind, TokenKind::LBrace));
                    }
                }
                TokenKind::LBracket => brackets += 1,
                TokenKind::RBracket => {
                    let Some(next_brackets) = brackets.checked_sub(1) else {
                        return false;
                    };
                    brackets = next_brackets;
                }
                TokenKind::LParen => parentheses += 1,
                TokenKind::RParen => {
                    let Some(next_parentheses) = parentheses.checked_sub(1) else {
                        return false;
                    };
                    parentheses = next_parentheses;
                }
                TokenKind::Semicolon if brackets == 0 => return false,
                TokenKind::Ident(_)
                | TokenKind::DoubleColon
                | TokenKind::Comma
                | TokenKind::Amp
                | TokenKind::Star
                | TokenKind::Const
                | TokenKind::Lifetime(_)
                | TokenKind::Fn
                | TokenKind::Arrow
                | TokenKind::I64
                | TokenKind::F32
                | TokenKind::F64
                | TokenKind::Bool
                | TokenKind::Str
                | TokenKind::Unit
                | TokenKind::Integer(_)
                | TokenKind::Semicolon => {}
                TokenKind::Eof => return false,
                _ => return false,
            }
        }
        false
    }

    fn binary_operator(&self) -> Option<(BinaryOp, u8)> {
        Some(match self.peek().kind {
            TokenKind::OrOr => (BinaryOp::Or, 1),
            TokenKind::AndAnd => (BinaryOp::And, 2),
            TokenKind::Pipe => (BinaryOp::BitOr, 3),
            TokenKind::Caret => (BinaryOp::BitXor, 4),
            TokenKind::Amp => (BinaryOp::BitAnd, 5),
            TokenKind::EqualEqual => (BinaryOp::Equal, 6),
            TokenKind::BangEqual => (BinaryOp::NotEqual, 6),
            TokenKind::Less => (BinaryOp::Less, 7),
            TokenKind::LessEqual => (BinaryOp::LessEqual, 7),
            TokenKind::Greater => (BinaryOp::Greater, 7),
            TokenKind::GreaterEqual => (BinaryOp::GreaterEqual, 7),
            TokenKind::ShiftLeft => (BinaryOp::ShiftLeft, 8),
            TokenKind::ShiftRight => (BinaryOp::ShiftRight, 8),
            TokenKind::Plus => (BinaryOp::Add, 9),
            TokenKind::Minus => (BinaryOp::Subtract, 9),
            TokenKind::Star => (BinaryOp::Multiply, 10),
            TokenKind::Slash => (BinaryOp::Divide, 10),
            TokenKind::Percent => (BinaryOp::Remainder, 10),
            _ => return None,
        })
    }
}
