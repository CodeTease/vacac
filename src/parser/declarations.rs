use super::*;

impl Parser {
    pub(super) fn parse_use(&mut self, is_public: bool) -> Result<Vec<UseDecl>, Diagnostic> {
        let diagnostics_before = self.diagnostics.len();
        let start = self.consume(&TokenKind::Use, "`use`")?;
        if is_public {
            return Err(Diagnostic::at(
                Span::from(&start).into(),
                "`pub use` is not supported; imports are private to the declaring module",
            ));
        }
        let mut path = vec![self.take_path_segment("imported name")?];
        let path_start = self.previous().clone();
        let mut grouped = false;
        while self.take(&TokenKind::DoubleColon) {
            if self.at(&TokenKind::LBrace) {
                grouped = true;
                break;
            }
            path.push(self.take_path_segment("name after `::` in import")?);
        }
        let mut imports = Vec::new();
        if grouped {
            self.consume(&TokenKind::LBrace, "`{` in grouped import")?;
            if self.at(&TokenKind::RBrace) {
                return Err(unexpected(self.peek(), "at least one grouped import"));
            }
            loop {
                let member_start = self.peek().clone();
                let name = self.take_path_segment("grouped import name")?;
                let alias = self.parse_optional_alias()?;
                let mut member_path = path.clone();
                member_path.push(name);
                let mut span = Span::from(&member_start);
                span.end_column = self.previous().end_column;
                imports.push(UseDecl {
                    path: member_path,
                    alias,
                    span,
                    module: self.module.clone(),
                });
                if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RBrace) {
                    break;
                }
            }
            self.consume(&TokenKind::RBrace, "`}` after grouped imports")?;
        } else {
            let alias = self.parse_optional_alias()?;
            let mut span = Span::from(&path_start);
            let path_end = self.previous().clone();
            if path_end.line == path_start.line {
                span.end_column = path_end.end_column;
            }
            imports.push(UseDecl {
                path,
                alias,
                span,
                module: self.module.clone(),
            });
        }
        if !self.take(&TokenKind::Semicolon) {
            let error = unexpected(self.peek(), "`;` after import");
            return Err(if self.diagnostics.len() == diagnostics_before {
                missing_semicolon(error, self.previous(), "import")
            } else {
                error
            });
        }
        Ok(imports)
    }

    fn parse_optional_alias(&mut self) -> Result<Option<String>, Diagnostic> {
        if !self.take(&TokenKind::As) {
            return Ok(None);
        }
        let alias = self.take_ident("import alias after `as`")?;
        if matches!(alias.as_str(), "Self" | "Weak" | "Future" | "NativeTask") {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                format!("`{alias}` is reserved and cannot name an import"),
            ));
        }
        Ok(Some(alias))
    }

    /// Module path segments may name the `str` module even though `str` is a
    /// built-in type keyword in every other position.
    pub(super) fn take_path_segment(&mut self, expected: &str) -> Result<String, Diagnostic> {
        if matches!(self.peek().kind, TokenKind::Str) {
            self.advance();
            return Ok("str".into());
        }
        self.take_ident(expected)
    }

    pub(super) fn parse_global(
        &mut self,
        is_public: bool,
        mutable: bool,
    ) -> Result<GlobalDecl, Diagnostic> {
        let diagnostics_before = self.diagnostics.len();
        let start = self.advance().clone();
        let name = self.take_ident("global name")?;
        let ty = if self.take(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.consume(&TokenKind::Equal, "`=` in global initializer")?;
        let value = self.parse_expression(0)?;
        if !self.take(&TokenKind::Semicolon) {
            let error = unexpected(self.peek(), "`;` after global initializer");
            return Err(if self.diagnostics.len() == diagnostics_before {
                missing_semicolon(error, self.previous(), "global initializer")
            } else {
                error
            });
        }
        Ok(GlobalDecl {
            name,
            ty,
            value,
            mutable,
            span: Span::from(&start),
            is_public,
            module: self.module.clone(),
        })
    }

    pub(super) fn parse_enum(&mut self, is_public: bool) -> Result<EnumDecl, Diagnostic> {
        let start = self.consume(&TokenKind::Enum, "`enum`")?;
        let name = self.take_ident("enum name")?;
        if name == "Self" {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                "`Self` is reserved and cannot name a type",
            ));
        }
        if matches!(name.as_str(), "Weak" | "Future" | "NativeTask") {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                format!("`{name}` is reserved and cannot name a type"),
            ));
        }
        let (generic_params, lifetime_params) = self.parse_generic_parameters_with_lifetimes()?;
        let previous_type_parameters = std::mem::replace(
            &mut self.type_parameters,
            generic_params
                .iter()
                .map(|parameter| parameter.name.clone())
                .collect(),
        );
        let previous_lifetimes = std::mem::replace(
            &mut self.lifetime_parameters,
            lifetime_params.iter().cloned().collect(),
        );
        self.consume(&TokenKind::LBrace, "`{` after enum name")?;
        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let variant_token = self.peek().clone();
            let variant_name = self.take_ident("enum variant name")?;
            let payload = if self.take(&TokenKind::LParen) {
                let mut payload = Vec::new();
                if self.at(&TokenKind::RParen) {
                    return Err(unexpected(self.peek(), "at least one enum payload type"));
                }
                loop {
                    let payload_type = self.parse_type()?;
                    let declared = self.lifetime_parameters.clone();
                    self.validate_lifetime_use(
                        &payload_type,
                        &declared,
                        Span::from(&variant_token),
                    )?;
                    payload.push(payload_type);
                    if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                        break;
                    }
                }
                self.consume(&TokenKind::RParen, "`)`")?;
                payload
            } else {
                Vec::new()
            };
            variants.push(EnumVariant {
                name: variant_name,
                payload,
                span: Span::from(&variant_token),
            });
            if !self.take(&TokenKind::Comma) && !self.at(&TokenKind::RBrace) {
                return Err(unexpected(self.peek(), "`,` or `}` after enum variant"));
            }
        }
        if variants.is_empty() {
            self.type_parameters = previous_type_parameters;
            self.lifetime_parameters = previous_lifetimes;
            return Err(unexpected(self.peek(), "at least one enum variant"));
        }
        self.consume(&TokenKind::RBrace, "`}` after enum variants")?;
        self.type_parameters = previous_type_parameters;
        self.lifetime_parameters = previous_lifetimes;
        Ok(EnumDecl {
            name,
            generic_params,
            lifetime_params,
            variants,
            span: Span::from(&start),
            is_public,
            module: self.module.clone(),
        })
    }

    pub(super) fn parse_struct(&mut self, is_public: bool) -> Result<StructDecl, Diagnostic> {
        let start = self.consume(&TokenKind::Struct, "`struct`")?;
        let name = self.take_ident("struct name")?;
        if name == "Self" {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                "`Self` is reserved and cannot name a type",
            ));
        }
        if matches!(name.as_str(), "Weak" | "Future" | "NativeTask") {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                format!("`{name}` is reserved and cannot name a type"),
            ));
        }
        let (generic_params, lifetime_params) = self.parse_generic_parameters_with_lifetimes()?;
        let previous_type_parameters = std::mem::replace(
            &mut self.type_parameters,
            generic_params
                .iter()
                .map(|parameter| parameter.name.clone())
                .collect(),
        );
        let previous_lifetimes = std::mem::replace(
            &mut self.lifetime_parameters,
            lifetime_params.iter().cloned().collect(),
        );
        self.consume(&TokenKind::LBrace, "`{` after struct name")?;
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let field_token = self.peek().clone();
            let field_name = self.take_ident("struct field name")?;
            self.consume(&TokenKind::Colon, "`:` after struct field name")?;
            let ty = self.parse_type()?;
            let declared = self.lifetime_parameters.clone();
            self.validate_lifetime_use(&ty, &declared, Span::from(&field_token))?;
            fields.push(StructField {
                name: field_name,
                ty,
                span: Span::from(&field_token),
            });
            if !self.take(&TokenKind::Comma) && !self.at(&TokenKind::RBrace) {
                return Err(unexpected(self.peek(), "`,` or `}` after struct field"));
            }
        }
        if fields.is_empty() {
            self.type_parameters = previous_type_parameters;
            self.lifetime_parameters = previous_lifetimes;
            return Err(unexpected(self.peek(), "at least one struct field"));
        }
        self.consume(&TokenKind::RBrace, "`}` after struct fields")?;
        self.type_parameters = previous_type_parameters;
        self.lifetime_parameters = previous_lifetimes;
        Ok(StructDecl {
            name,
            generic_params,
            lifetime_params,
            fields,
            span: Span::from(&start),
            is_public,
            module: self.module.clone(),
        })
    }

    pub(super) fn parse_function(
        &mut self,
        is_public: bool,
        is_async: bool,
    ) -> Result<Function, Diagnostic> {
        let start = if is_async {
            let start = self.consume(&TokenKind::Async, "`async`")?;
            self.consume(&TokenKind::Fn, "`fn` after `async`")?;
            start
        } else {
            self.consume(&TokenKind::Fn, "`fn`")?
        };
        let name = self.take_ident("function name")?;
        let (generic_params, lifetime_params) = self.parse_function_generics()?;
        for parameter in &generic_params {
            if self.type_parameters.contains(&parameter.name) {
                return Err(Diagnostic::at(
                    parameter.span.into(),
                    format!(
                        "generic parameter `{}` shadows an outer type parameter",
                        parameter.name
                    ),
                ));
            }
        }
        let type_parameter_names: HashSet<String> = generic_params
            .iter()
            .map(|parameter| parameter.name.clone())
            .collect();
        if let Some(duplicate) = lifetime_params
            .iter()
            .find(|name| type_parameter_names.contains(*name))
        {
            return Err(Diagnostic::at(
                Span::from(&start).into(),
                format!("`{duplicate}` cannot be both a type and lifetime parameter"),
            ));
        }
        let mut all_type_parameters = self.type_parameters.clone();
        all_type_parameters.extend(type_parameter_names);
        let previous_type_parameters =
            std::mem::replace(&mut self.type_parameters, all_type_parameters);
        let declared_lifetimes: HashSet<String> = lifetime_params.iter().cloned().collect();
        let previous_lifetimes =
            std::mem::replace(&mut self.lifetime_parameters, declared_lifetimes.clone());
        let result = (|| {
            self.consume(&TokenKind::LParen, "`(`")?;
            let mut params = Vec::new();
            if !self.at(&TokenKind::RParen) {
                loop {
                    let param_name = self.take_ident("parameter name")?;
                    let param_span = Span::from(self.previous());
                    self.consume(&TokenKind::Colon, "`:`")?;
                    let ty = self.parse_type()?;
                    self.validate_lifetime_use(&ty, &declared_lifetimes, param_span)?;
                    params.push(Param {
                        name: param_name,
                        ty,
                        span: param_span,
                    });
                    if !self.take(&TokenKind::Comma) {
                        break;
                    }
                    if self.at(&TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.consume(&TokenKind::RParen, "`)`")?;
            self.consume(&TokenKind::Arrow, "`->`")?;
            let return_type = self.parse_type()?;
            self.validate_lifetime_use(&return_type, &declared_lifetimes, Span::from(&start))?;
            let previous_self = self.self_type_allowed;
            self.self_type_allowed = false;
            let body = self.parse_block();
            self.self_type_allowed = previous_self;
            let body = body?;
            Ok(Function {
                name,
                is_async,
                generic_params,
                lifetime_params,
                params,
                return_type,
                body,
                span: Span::from(&start),
                is_public,
                module: self.module.clone(),
            })
        })();
        self.type_parameters = previous_type_parameters;
        self.lifetime_parameters = previous_lifetimes;
        result
    }

    pub(super) fn parse_extern_function(
        &mut self,
        is_public: bool,
    ) -> Result<ExternFunction, Diagnostic> {
        let is_async_native = self.take(&TokenKind::AsyncNative);
        let start = self.consume(&TokenKind::Extern, "`extern`")?;
        if !is_async_native && self.at(&TokenKind::Async) {
            let span = Span::from(self.advance());
            return Err(Diagnostic::at(
                span.into(),
                "async extern functions are not supported",
            ));
        }
        match self.advance().kind.clone() {
            TokenKind::StringLit(abi) if abi == "C" => {}
            _ => return Err(unexpected(self.previous(), "the ABI string `\"C\"`")),
        }
        self.consume(&TokenKind::Fn, "`fn` after the ABI string")?;
        let name = self.take_ident("external function name")?;
        let link_name = name.clone();
        self.consume(&TokenKind::LParen, "`(`")?;
        let mut params = Vec::new();
        if !self.at(&TokenKind::RParen) {
            loop {
                let param_name = self.take_ident("parameter name")?;
                let param_span = Span::from(self.previous());
                self.consume(&TokenKind::Colon, "`:`")?;
                let ty = self.parse_type()?;
                params.push(Param {
                    name: param_name,
                    ty,
                    span: param_span,
                });
                if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                    break;
                }
            }
        }
        self.consume(&TokenKind::RParen, "`)`")?;
        self.consume(&TokenKind::Arrow, "`->`")?;
        let return_type = self.parse_type()?;
        self.consume(
            &TokenKind::Semicolon,
            "`;` after external function declaration",
        )?;
        Ok(ExternFunction {
            name,
            link_name,
            is_async_native,
            params,
            return_type,
            span: Span::from(&start),
            is_public,
            module: self.module.clone(),
        })
    }

    pub(super) fn parse_trait(&mut self, is_public: bool) -> Result<TraitDecl, Diagnostic> {
        let start = self.consume(&TokenKind::Trait, "`trait`")?;
        let name = self.take_ident("trait name")?;
        if name == "Self" {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                "`Self` is reserved and cannot name a type",
            ));
        }
        if matches!(name.as_str(), "Weak" | "Future" | "NativeTask") {
            return Err(Diagnostic::at(
                Span::from(self.previous()).into(),
                format!("`{name}` is reserved and cannot name a type"),
            ));
        }
        let generic_params = self.parse_generic_parameters()?;
        let previous_type_parameters = std::mem::replace(
            &mut self.type_parameters,
            generic_params
                .iter()
                .map(|parameter| parameter.name.clone())
                .collect(),
        );
        let previous_lifetimes = std::mem::take(&mut self.lifetime_parameters);
        let previous_self = std::mem::replace(&mut self.self_type_allowed, true);
        let result = (|| {
            self.consume(&TokenKind::LBrace, "`{` after trait name")?;
            let mut functions = Vec::new();
            while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                functions.push(self.parse_trait_function()?);
            }
            self.consume(&TokenKind::RBrace, "`}` after trait functions")?;
            Ok(TraitDecl {
                name,
                generic_params,
                functions,
                span: Span::from(&start),
                is_public,
                module: self.module.clone(),
            })
        })();
        self.type_parameters = previous_type_parameters;
        self.lifetime_parameters = previous_lifetimes;
        self.self_type_allowed = previous_self;
        result
    }

    fn parse_trait_function(&mut self) -> Result<TraitFunction, Diagnostic> {
        let is_async = self.at(&TokenKind::Async);
        let start = if is_async {
            let start = self.consume(&TokenKind::Async, "`async`")?;
            self.consume(&TokenKind::Fn, "`fn` after `async` in trait declaration")?;
            start
        } else {
            self.consume(&TokenKind::Fn, "`fn` in trait declaration")?
        };
        let name = self.take_ident("trait function name")?;
        let (generic_params, lifetime_params) = self.parse_function_generics()?;
        if !lifetime_params.is_empty() {
            return Err(Diagnostic::at(
                Span::from(&start).into(),
                "trait functions cannot declare lifetime parameters",
            ));
        }
        for parameter in &generic_params {
            if self.type_parameters.contains(&parameter.name) {
                return Err(Diagnostic::at(
                    parameter.span.into(),
                    format!(
                        "generic parameter `{}` shadows an outer type parameter",
                        parameter.name
                    ),
                ));
            }
        }
        let previous_type_parameters = self.type_parameters.clone();
        self.type_parameters.extend(
            generic_params
                .iter()
                .map(|parameter| parameter.name.clone()),
        );
        let result = (|| {
            self.consume(&TokenKind::LParen, "`(`")?;
            let mut params = Vec::new();
            if !self.at(&TokenKind::RParen) {
                loop {
                    let param_name = self.take_ident("parameter name")?;
                    let param_span = Span::from(self.previous());
                    self.consume(&TokenKind::Colon, "`:`")?;
                    let ty = self.parse_type()?;
                    params.push(Param {
                        name: param_name,
                        ty,
                        span: param_span,
                    });
                    if !self.take(&TokenKind::Comma) {
                        break;
                    }
                    if self.at(&TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.consume(&TokenKind::RParen, "`)`")?;
            self.consume(&TokenKind::Arrow, "`->`")?;
            let return_type = self.parse_type()?;
            // Trait default bodies are parsed with `Self` still allowed, so inherited
            // bodies may annotate locals and qualify sibling calls with `Self`.
            let body = if self.at(&TokenKind::LBrace) {
                Some(self.parse_block()?)
            } else {
                self.consume(
                    &TokenKind::Semicolon,
                    "`;` or a `{` default body after trait function signature",
                )?;
                None
            };
            Ok(TraitFunction {
                name,
                is_async,
                generic_params,
                params,
                return_type,
                body,
                span: Span::from(&start),
            })
        })();
        self.type_parameters = previous_type_parameters;
        result
    }

    pub(super) fn parse_impl(&mut self, is_public: bool) -> Result<ImplDecl, Diagnostic> {
        let start = self.consume(&TokenKind::Impl, "`impl`")?;
        if is_public {
            return Err(Diagnostic::at(
                Span::from(&start).into(),
                "`pub impl` is not supported; impls are globally coherent and have no visibility",
            ));
        }
        let generic_params = self.parse_generic_parameters()?;
        let previous_type_parameters = std::mem::replace(
            &mut self.type_parameters,
            generic_params
                .iter()
                .map(|parameter| parameter.name.clone())
                .collect(),
        );
        let previous_lifetimes = std::mem::take(&mut self.lifetime_parameters);
        let previous_self = std::mem::replace(&mut self.self_type_allowed, false);
        let result = (|| {
            let trait_ref = self.parse_trait_ref()?;
            self.consume(&TokenKind::For, "`for` after trait name")?;
            let target_span = Span::from(self.peek());
            self.self_type_allowed = false;
            let target = self.parse_type()?;
            if target == Type::Unit {
                return Err(Diagnostic::at(
                    target_span.into(),
                    "traits cannot be implemented for type `unit`",
                ));
            }
            self.self_type_allowed = true;
            self.consume(&TokenKind::LBrace, "`{` after impl target")?;
            let mut functions = Vec::new();
            while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                if self.at(&TokenKind::Pub) {
                    return Err(unexpected(self.peek(), "an impl function without `pub`"));
                }
                let is_async = self.at(&TokenKind::Async);
                let function = self.parse_function(false, is_async)?;
                if !function.lifetime_params.is_empty() {
                    return Err(Diagnostic::at(
                        function.span.into(),
                        "impl functions cannot declare lifetime parameters",
                    ));
                }
                functions.push(function);
            }
            self.consume(&TokenKind::RBrace, "`}` after impl functions")?;
            Ok(ImplDecl {
                trait_name: trait_ref.name,
                trait_arguments: trait_ref.type_arguments,
                target,
                generic_params,
                functions,
                span: Span::from(&start),
                trait_span: trait_ref.span,
                target_span,
                module: self.module.clone(),
            })
        })();
        self.type_parameters = previous_type_parameters;
        self.lifetime_parameters = previous_lifetimes;
        self.self_type_allowed = previous_self;
        result
    }

    pub(super) fn parse_type(&mut self) -> Result<Type, Diagnostic> {
        self.enter_nesting()?;
        let parsed = self.parse_type_inner();
        self.leave_nesting();
        parsed
    }

    fn parse_type_inner(&mut self) -> Result<Type, Diagnostic> {
        if self.take(&TokenKind::Amp) {
            let lifetime = if let TokenKind::Lifetime(name) = &self.peek().kind {
                if name != "static" && name != "_" && !self.lifetime_parameters.contains(name) {
                    return Err(Diagnostic::at(
                        Span::from(self.peek()).into(),
                        format!("undeclared lifetime `'{name}`"),
                    ));
                }
                let name = name.clone();
                self.advance();
                Some(name)
            } else {
                None
            };
            if matches!(&self.peek().kind, TokenKind::Ident(name) if name == "mut") {
                self.advance();
                Ok(Type::MutableReference(
                    Box::new(self.parse_type()?),
                    lifetime,
                ))
            } else {
                Ok(Type::Reference(Box::new(self.parse_type()?), lifetime))
            }
        } else if self.take(&TokenKind::Star) {
            let mutable = if matches!(&self.peek().kind, TokenKind::Ident(name) if name == "mut") {
                self.advance();
                true
            } else if self.take(&TokenKind::Const) {
                false
            } else {
                return Err(unexpected(
                    self.peek(),
                    "`mut` or `const` after `*` in raw pointer type",
                ));
            };
            Ok(Type::RawPointer(Box::new(self.parse_type()?), mutable))
        } else if self.take(&TokenKind::Fn) {
            self.consume(&TokenKind::LParen, "`(` after `fn` in function type")?;
            let mut params = Vec::new();
            if !self.at(&TokenKind::RParen) {
                loop {
                    params.push(self.parse_type()?);
                    if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.consume(&TokenKind::RParen, "`)` after function type parameters")?;
            self.consume(&TokenKind::Arrow, "`->` in function type")?;
            Ok(Type::Function(params, Box::new(self.parse_type()?)))
        } else if self.take(&TokenKind::LParen) {
            if self.take(&TokenKind::RParen) {
                return Ok(Type::Unit);
            }
            let first = self.parse_type()?;
            if !self.take(&TokenKind::Comma) {
                self.consume(&TokenKind::RParen, "`)` after grouped type")?;
                return Ok(first);
            }
            let mut elements = vec![first];
            if !self.at(&TokenKind::RParen) {
                loop {
                    elements.push(self.parse_type()?);
                    if !self.take(&TokenKind::Comma) || self.at(&TokenKind::RParen) {
                        break;
                    }
                }
            }
            self.consume(&TokenKind::RParen, "`)` after tuple type")?;
            Ok(Type::Tuple(elements))
        } else if self.take(&TokenKind::I64) {
            Ok(Type::I64)
        } else if self.take(&TokenKind::F32) {
            Ok(Type::F32)
        } else if self.take(&TokenKind::F64) {
            Ok(Type::F64)
        } else if self.take(&TokenKind::Bool) {
            Ok(Type::Bool)
        } else if matches!(&self.peek().kind, TokenKind::Str)
            && !matches!(&self.peek_n(1).kind, TokenKind::DoubleColon)
        {
            self.advance();
            Ok(Type::Str)
        } else if self.take(&TokenKind::Unit) {
            Ok(Type::Unit)
        } else if self.take(&TokenKind::LBracket) {
            let element = self.parse_type()?;
            self.consume(&TokenKind::Semicolon, "`;` in array type")?;
            let length = match self.advance().kind {
                TokenKind::Integer(length) if length <= u32::MAX as u64 => length as u32,
                TokenKind::Integer(_) => {
                    return Err(unexpected(
                        self.previous(),
                        "array length no greater than 4294967295",
                    ));
                }
                _ => return Err(unexpected(self.previous(), "array length")),
            };
            self.consume(&TokenKind::RBracket, "`]`")?;
            Ok(Type::Array(Box::new(element), length))
        } else if matches!(&self.peek().kind, TokenKind::Ident(_))
            || (matches!(&self.peek().kind, TokenKind::Str)
                && matches!(&self.peek_n(1).kind, TokenKind::DoubleColon))
        {
            let first = self.take_path_segment("type name")?;
            if first == "Self" {
                if !self.self_type_allowed {
                    return Err(Diagnostic::at(
                        Span::from(self.previous()).into(),
                        "`Self` is only available in trait and impl declarations",
                    ));
                }
                return Ok(Type::SelfType);
            }
            if self.type_parameters.contains(&first) {
                return Ok(Type::Parameter(first));
            }
            if first == "Weak" {
                self.consume(&TokenKind::Less, "`<` after `Weak`")?;
                self.type_list_depth += 1;
                let inner = self.parse_type()?;
                self.close_type_list("the weak pointer type")?;
                return Ok(Type::Weak(Box::new(inner)));
            }
            if matches!(first.as_str(), "Future" | "NativeTask") {
                self.consume(&TokenKind::Less, "`<` after task type")?;
                self.type_list_depth += 1;
                let payload = self.parse_type()?;
                self.close_type_list("the task result type")?;
                return Ok(if first == "Future" {
                    Type::Future(Box::new(payload))
                } else {
                    Type::NativeTask(Box::new(payload))
                });
            }
            if first == "Vec" {
                self.consume(&TokenKind::Less, "`<` after `Vec`")?;
                self.type_list_depth += 1;
                let element = self.parse_type()?;
                self.close_type_list("the vector type")?;
                return Ok(Type::Vector(Box::new(element)));
            }
            let mut segments = vec![first];
            while self.take(&TokenKind::DoubleColon) {
                segments.push(self.take_path_segment("type name after `::`")?);
            }
            let name = segments.join("::");
            if self.take(&TokenKind::Less) {
                self.type_list_depth += 1;
                let mut arguments = Vec::new();
                if self.at(&TokenKind::Greater) || self.at(&TokenKind::ShiftRight) {
                    return Err(unexpected(
                        self.peek(),
                        "at least one generic type argument",
                    ));
                }
                loop {
                    if let TokenKind::Lifetime(name) = &self.peek().kind {
                        if name != "static"
                            && name != "_"
                            && !self.lifetime_parameters.contains(name)
                        {
                            return Err(Diagnostic::at(
                                Span::from(self.peek()).into(),
                                format!("undeclared lifetime `'{name}`"),
                            ));
                        }
                        let name = name.clone();
                        self.advance();
                        arguments.push(Type::Lifetime(name));
                    } else {
                        arguments.push(self.parse_type()?);
                    }
                    if self.type_close_debt > 0 {
                        // A `>>` consumed this type's closing `>` together with
                        // an enclosing one; the following comma belongs to that
                        // enclosing argument list.
                        break;
                    }
                    if !self.take(&TokenKind::Comma) {
                        break;
                    }
                    if self.at(&TokenKind::Greater) || self.at(&TokenKind::ShiftRight) {
                        break;
                    }
                }
                self.close_type_list("the generic type arguments")?;
                Ok(Type::Applied(name, arguments))
            } else {
                Ok(Type::Named(name))
            }
        } else {
            Err(unexpected(
                self.peek(),
                "type `i64`, `f32`, `f64`, `bool`, `str`, `unit`, a named type, reference type, tuple type, function type, or `[element; length]`",
            ))
        }
    }

    fn validate_lifetime_use(
        &self,
        ty: &Type,
        declared: &HashSet<String>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        fn visit(ty: &Type, declared: &HashSet<String>, span: Span) -> Result<(), Diagnostic> {
            match ty {
                Type::Reference(element, lifetime) | Type::MutableReference(element, lifetime) => {
                    if let Some(lifetime) = lifetime {
                        if lifetime != "static" && lifetime != "_" && !declared.contains(lifetime) {
                            return Err(Diagnostic::at(
                                span.into(),
                                format!("undeclared lifetime `'{lifetime}`"),
                            ));
                        }
                    } else if !declared.is_empty() {
                        return Err(Diagnostic::at(
                            span.into(),
                            "references in lifetime-generic declarations must name a lifetime",
                        ));
                    }
                    visit(element, declared, span)
                }
                Type::Lifetime(lifetime) => {
                    if lifetime != "static" && lifetime != "_" && !declared.contains(lifetime) {
                        return Err(Diagnostic::at(
                            span.into(),
                            format!("undeclared lifetime `'{lifetime}`"),
                        ));
                    }
                    Ok(())
                }
                Type::Array(element, _)
                | Type::Vector(element)
                | Type::Weak(element)
                | Type::Future(element)
                | Type::NativeTask(element)
                | Type::RawPointer(element, _) => visit(element, declared, span),
                Type::Tuple(elements) | Type::Applied(_, elements) => {
                    for element in elements {
                        visit(element, declared, span)?;
                    }
                    Ok(())
                }
                Type::Function(params, result) => {
                    for param in params {
                        visit(param, declared, span)?;
                    }
                    visit(result, declared, span)
                }
                _ => Ok(()),
            }
        }
        visit(ty, declared, span)
    }

    fn parse_generic_parameters(&mut self) -> Result<Vec<GenericParam>, Diagnostic> {
        let mut parameters = self.parse_generic_parameter_list()?;
        let names = parameters
            .iter()
            .map(|parameter| parameter.name.clone())
            .collect::<HashSet<_>>();
        for parameter in &mut parameters {
            for bound in &mut parameter.bounds {
                for argument in &mut bound.type_arguments {
                    reclassify_parameter_names(argument, &names);
                }
            }
        }
        Ok(parameters)
    }

    fn parse_generic_parameter_list(&mut self) -> Result<Vec<GenericParam>, Diagnostic> {
        if !self.take(&TokenKind::Less) {
            return Ok(Vec::new());
        }
        self.type_list_depth += 1;
        let mut parameters = Vec::new();
        loop {
            let token = self.peek().clone();
            let name = self.take_ident("generic parameter")?;
            if matches!(name.as_str(), "Self" | "Weak" | "Future" | "NativeTask") {
                return Err(Diagnostic::at(
                    Span::from(&token).into(),
                    format!("`{name}` is reserved and cannot be a generic parameter"),
                ));
            }
            if parameters
                .iter()
                .any(|parameter: &GenericParam| parameter.name == name)
            {
                return Err(Diagnostic::at(
                    Span::from(&token).into(),
                    format!("generic parameter `{name}` is defined more than once"),
                ));
            }
            let bounds = if self.take(&TokenKind::Colon) {
                self.parse_trait_bounds()?
            } else {
                Vec::new()
            };
            parameters.push(GenericParam {
                name,
                bounds,
                span: Span::from(&token),
            });
            if !self.take(&TokenKind::Comma) {
                break;
            }
            if self.at(&TokenKind::Greater) {
                return Err(unexpected(self.peek(), "generic parameter after `,`"));
            }
        }
        self.close_type_list("the generic parameter list")?;
        Ok(parameters)
    }

    fn parse_trait_bounds(&mut self) -> Result<Vec<TraitRef>, Diagnostic> {
        let mut bounds = Vec::new();
        loop {
            bounds.push(self.parse_trait_ref()?);
            if !self.take(&TokenKind::Plus) {
                break;
            }
            if self.at(&TokenKind::Greater) {
                return Err(unexpected(self.peek(), "trait bound after `+`"));
            }
        }
        Ok(bounds)
    }

    pub(super) fn parse_trait_ref(&mut self) -> Result<TraitRef, Diagnostic> {
        let token = self.peek().clone();
        let mut segments = vec![self.take_ident("trait name")?];
        while self.take(&TokenKind::DoubleColon) {
            segments.push(self.take_ident("trait name after `::`")?);
        }
        let mut type_arguments = Vec::new();
        if self.take(&TokenKind::Less) {
            self.type_list_depth += 1;
            if self.at(&TokenKind::Greater) || self.at(&TokenKind::ShiftRight) {
                return Err(unexpected(
                    self.peek(),
                    "at least one generic type argument",
                ));
            }
            loop {
                type_arguments.push(self.parse_type()?);
                if self.type_close_debt > 0 {
                    break;
                }
                if !self.take(&TokenKind::Comma) {
                    break;
                }
                if self.at(&TokenKind::Greater) || self.at(&TokenKind::ShiftRight) {
                    break;
                }
            }
            self.close_type_list("the trait type arguments")?;
        }
        Ok(TraitRef {
            name: segments.join("::"),
            type_arguments,
            span: Span::from(&token),
        })
    }

    fn parse_function_generics(&mut self) -> Result<(Vec<GenericParam>, Vec<String>), Diagnostic> {
        self.parse_generic_parameters_with_lifetimes()
    }

    /// Parse a generic parameter list that may contain both named lifetimes and
    /// type parameters. Function declarations, structs, and enums all use this
    /// form; traits and impls deliberately remain type-only.
    fn parse_generic_parameters_with_lifetimes(
        &mut self,
    ) -> Result<(Vec<GenericParam>, Vec<String>), Diagnostic> {
        if !self.take(&TokenKind::Less) {
            return Ok((Vec::new(), Vec::new()));
        }
        self.type_list_depth += 1;
        let mut type_parameters: Vec<GenericParam> = Vec::new();
        let mut lifetime_parameters = Vec::new();
        loop {
            match self.peek().kind.clone() {
                TokenKind::Lifetime(parameter) => {
                    let token = self.advance().clone();
                    if parameter == "static" || parameter == "_" {
                        return Err(Diagnostic::at(
                            Span::from(&token).into(),
                            "`'static` and `'_` are reserved and cannot be declared as lifetime parameters",
                        ));
                    }
                    if lifetime_parameters.contains(&parameter) {
                        return Err(Diagnostic::at(
                            Span::from(&token).into(),
                            format!("lifetime parameter `'{parameter}` is defined more than once"),
                        ));
                    }
                    if type_parameters
                        .iter()
                        .any(|type_parameter| type_parameter.name == parameter)
                    {
                        return Err(Diagnostic::at(
                            Span::from(&token).into(),
                            format!("`{parameter}` cannot be both a type and lifetime parameter"),
                        ));
                    }
                    lifetime_parameters.push(parameter);
                }
                TokenKind::Ident(parameter) => {
                    let token = self.advance().clone();
                    if matches!(
                        parameter.as_str(),
                        "Self" | "Weak" | "Future" | "NativeTask"
                    ) {
                        return Err(Diagnostic::at(
                            Span::from(&token).into(),
                            format!("`{parameter}` is reserved and cannot be a generic parameter"),
                        ));
                    }
                    if type_parameters
                        .iter()
                        .any(|type_parameter| type_parameter.name == parameter)
                    {
                        return Err(Diagnostic::at(
                            Span::from(&token).into(),
                            format!("generic parameter `{parameter}` is defined more than once"),
                        ));
                    }
                    if lifetime_parameters.contains(&parameter) {
                        return Err(Diagnostic::at(
                            Span::from(&token).into(),
                            format!("`{parameter}` cannot be both a type and lifetime parameter"),
                        ));
                    }
                    let bounds = if self.take(&TokenKind::Colon) {
                        self.parse_trait_bounds()?
                    } else {
                        Vec::new()
                    };
                    type_parameters.push(GenericParam {
                        name: parameter,
                        bounds,
                        span: Span::from(&token),
                    });
                }
                TokenKind::Less => {
                    return Err(unexpected(
                        self.peek(),
                        "generic type parameter or named lifetime parameter such as `'a`",
                    ));
                }
                _ => {
                    return Err(unexpected(
                        self.peek(),
                        "generic type parameter or named lifetime parameter such as `'a`",
                    ));
                }
            }
            if !self.take(&TokenKind::Comma) {
                break;
            }
            if self.at(&TokenKind::Greater) {
                return Err(unexpected(
                    self.peek(),
                    "generic or lifetime parameter after `,`",
                ));
            }
        }
        self.close_type_list("the generic parameter list")?;
        let names = type_parameters
            .iter()
            .map(|parameter| parameter.name.clone())
            .collect::<HashSet<_>>();
        for parameter in &mut type_parameters {
            for bound in &mut parameter.bounds {
                for argument in &mut bound.type_arguments {
                    reclassify_parameter_names(argument, &names);
                }
            }
        }
        Ok((type_parameters, lifetime_parameters))
    }
}

/// Rewrite names that were parsed before the complete generic parameter list
/// was known, so `T: Convert<U>, U` treats `U` as a parameter rather than a
/// named type.
fn reclassify_parameter_names(ty: &mut Type, names: &HashSet<String>) {
    match ty {
        Type::Named(name) if names.contains(name) => {
            let parameter = name.clone();
            *ty = Type::Parameter(parameter);
        }
        Type::Array(element, _)
        | Type::Vector(element)
        | Type::Weak(element)
        | Type::Future(element)
        | Type::NativeTask(element)
        | Type::Reference(element, _)
        | Type::MutableReference(element, _)
        | Type::RawPointer(element, _) => reclassify_parameter_names(element, names),
        Type::Tuple(elements) | Type::Applied(_, elements) => {
            for element in elements {
                reclassify_parameter_names(element, names);
            }
        }
        Type::Function(params, result) => {
            for param in params {
                reclassify_parameter_names(param, names);
            }
            reclassify_parameter_names(result, names);
        }
        _ => {}
    }
}
