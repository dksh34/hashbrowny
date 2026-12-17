//! Recursive-Descent Structured English Parser (`src/grammar/parser.rs`)
//!
//! Parses Hashbrowny `.hsb` scripts and interactive lines into an [`Program`] AST.
//! Gracefully skips optional English filler articles/politeness words (`the`, `a`,
//! `an`, `please`) in natural grammatical slots without colliding with variable names.

use crate::grammar::ast::*;
use crate::grammar::lexer::{is_filler_word, Token, TokenKind};
use anyhow::{anyhow, bail, Result};

fn is_non_noun_follower(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "to"
            | "as"
            | "equals"
            | "equal"
            | "is"
            | "does"
            | "contains"
            | "starts"
            | "ends"
            | "exists"
            | "plus"
            | "minus"
            | "multiplied"
            | "divided"
            | "modulo"
            | "and"
            | "or"
            | "then"
            | "do"
            | "end"
            | "else"
    )
}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    stop_on_comparison: bool,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            stop_on_comparison: false,
        }
    }

    pub fn parse_program(&mut self) -> Result<Program> {
        let statements = self.parse_block_until(&[])?;
        self.skip_newlines();
        if !self.is_eof() {
            let tok = self.peek();
            bail!(
                "Unexpected token {:?} at line {}, col {}",
                tok.kind,
                tok.line,
                tok.col
            );
        }
        Ok(Program { statements })
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("tokens always ends with Eof"))
    }

    fn peek_n(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("tokens always ends with Eof"))
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    fn is_stmt_end(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Newline | TokenKind::Eof)
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek().kind, TokenKind::Newline) {
            self.advance();
        }
    }

    /// Skips optional filler words (`the`, `a`, `an`, `please`) only when they precede
    /// a noun/verb word rather than standing as a variable before an operator or clause keyword.
    fn skip_fillers(&mut self) {
        while let TokenKind::Word(w) = &self.peek().kind {
            if !is_filler_word(w) {
                break;
            }
            // Must be followed by another word that is not a binary/comparison/terminator keyword
            let can_skip = match &self.peek_n(1).kind {
                TokenKind::Word(next) => !is_non_noun_follower(next),
                _ => false,
            };
            if can_skip {
                self.advance();
            } else {
                break;
            }
        }
    }

    /// Checks whether the current token (ignoring leading fillers at `offset`) matches a keyword.
    fn peek_word_ci(&self, expected: &str) -> bool {
        match &self.peek().kind {
            TokenKind::Word(w) => w.eq_ignore_ascii_case(expected),
            _ => false,
        }
    }

    fn peek_n_word_ci(&self, offset: usize, expected: &str) -> bool {
        match &self.peek_n(offset).kind {
            TokenKind::Word(w) => w.eq_ignore_ascii_case(expected),
            _ => false,
        }
    }

    fn consume_word_ci(&mut self, expected: &str) -> bool {
        if self.peek_word_ci(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_word_ci(&mut self, expected: &str) -> Result<()> {
        self.skip_fillers();
        if self.consume_word_ci(expected) {
            Ok(())
        } else {
            let t = self.peek();
            bail!(
                "Expected '{}' but found {:?} at line {}, col {}",
                expected,
                t.kind,
                t.line,
                t.col
            );
        }
    }

    fn expect_ident(&mut self) -> Result<String> {
        let t = self.peek().clone();
        match t.kind {
            TokenKind::Word(w) => {
                self.advance();
                Ok(w)
            }
            _ => bail!(
                "Expected identifier at line {}, col {}, found {:?}",
                t.line,
                t.col,
                t.kind
            ),
        }
    }

    /// Parses statements until EOF or one of `terminators` (case-insensitive words like `"end"`, `"else"`).
    fn parse_block_until(&mut self, terminators: &[&str]) -> Result<Vec<Statement>> {
        let mut stmts = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_eof() {
                break;
            }

            // Check block terminators (allow optional leading `please`? No, terminators like `end`, `else`, `on` appear directly)
            if let TokenKind::Word(w) = &self.peek().kind {
                let lower = w.to_ascii_lowercase();
                if terminators.iter().any(|term| *term == lower) {
                    break;
                }
                // Special multi-word terminator `on error` inside `try` blocks
                if lower == "on"
                    && self.peek_n_word_ci(1, "error")
                    && terminators.contains(&"on_error")
                {
                    break;
                }
            }

            stmts.push(self.parse_statement()?);
        }
        Ok(stmts)
    }

    pub fn parse_statement(&mut self) -> Result<Statement> {
        self.skip_fillers();
        let tok = self.peek().clone();
        let word = match &tok.kind {
            TokenKind::Word(w) => w.to_ascii_lowercase(),
            _ => return Ok(Statement::CommandChain(self.parse_command_chain()?)),
        };

        match word.as_str() {
            "set" => self.parse_set_statement(),
            "append" => self.parse_append_statement(),
            "export" => self.parse_export_statement(),
            "load" if self.peek_n_word_ci(1, "script") || self.peek_n_word_ci(1, "the") => {
                self.advance(); // load
                self.skip_fillers();
                self.expect_word_ci("script")?;
                self.skip_fillers();
                let path = self.parse_expr()?;
                Ok(Statement::LoadScript { path })
            }
            "load" if self.peek_n_word_ci(1, "module") => {
                self.advance(); // load
                self.expect_word_ci("module")?;
                self.skip_fillers();
                let name = self.parse_expr()?;
                Ok(Statement::LoadModule { name })
            }
            "source" => {
                self.advance();
                self.skip_fillers();
                let path = self.parse_expr()?;
                Ok(Statement::LoadScript { path })
            }
            "if" => self.parse_if_statement(),
            "for" => self.parse_for_each_statement(),
            "while" => self.parse_while_statement(),
            "repeat" => self.parse_repeat_statement(),
            "try" => self.parse_try_statement(),
            "define" | "function" => self.parse_define_function(),
            "on" if self.is_signal_trap_start() => self.parse_on_signal(),
            "ask" => self.parse_ask_statement(),
            "confirm" => self.parse_confirm_statement(),
            "choose" => self.parse_choose_statement(),
            "with" if self.peek_n_word_ci(1, "spinner") => self.parse_spinner_statement(),
            "test" if !self.peek_n_word_ci(1, "port") => self.parse_test_statement(),
            "assert" => self.parse_assert_statement(),
            "listen" => self.parse_listen_server_statement(),
            "respond" if self.peek_n_word_ci(1, "with") => self.parse_http_respond_statement(),
            "return" => {
                self.advance();
                if self.is_stmt_end() {
                    Ok(Statement::Return(None))
                } else {
                    self.skip_fillers();
                    Ok(Statement::Return(Some(self.parse_expr()?)))
                }
            }
            "exit" => {
                self.advance();
                if self.is_stmt_end() {
                    Ok(Statement::Exit(None))
                } else {
                    let _ = self.consume_word_ci("with");
                    self.skip_fillers();
                    let _ = self.consume_word_ci("code");
                    self.skip_fillers();
                    Ok(Statement::Exit(Some(self.parse_expr()?)))
                }
            }
            "break" => {
                self.advance();
                Ok(Statement::Break)
            }
            "continue" => {
                self.advance();
                Ok(Statement::Continue)
            }
            _ => Ok(Statement::CommandChain(self.parse_command_chain()?)),
        }
    }

    fn is_signal_trap_start(&self) -> bool {
        // `on cancel ...`, `on exit ...`, `on interrupt ...`
        if !self.peek_word_ci("on") {
            return false;
        }
        matches!(
            &self.peek_n(1).kind,
            TokenKind::Word(w)
                if w.eq_ignore_ascii_case("cancel")
                    || w.eq_ignore_ascii_case("exit")
                    || w.eq_ignore_ascii_case("interrupt")
        )
    }

    /// Parses:
    /// - `set x to 10`
    /// - `set environment FOO to "bar"`
    /// - `set item 0 of items to "val"`
    /// - `set key "host" in config to "127.0.0.1"`
    /// - `set items[0] to "val"`
    fn parse_set_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("set")?;
        self.skip_fillers();

        // `set hostname to "<name>"`
        if self.peek_word_ci("hostname") && self.peek_n_word_ci(1, "to") {
            self.advance();
            self.advance();
            let name = self.parse_arg_expr()?;
            return Ok(Statement::CommandChain(CommandChain {
                first: Pipeline {
                    stages: vec![SingleCommand {
                        kind: CommandKind::SetHostname { name },
                        redirections: Vec::new(),
                    }],
                },
                rest: Vec::new(),
                in_background: false,
            }));
        }

        // `set json|yaml|toml|data "<path>" in "<file>" to <val>`
        if (self.peek_word_ci("json")
            || self.peek_word_ci("yaml")
            || self.peek_word_ci("toml")
            || self.peek_word_ci("data"))
            && !self.peek_n_word_ci(1, "to")
            && !matches!(self.peek_n(1).kind, TokenKind::LBracket)
        {
            self.advance();
            let query = self.parse_expr()?;
            self.expect_word_ci("in")?;
            let path = self.parse_arg_expr()?;
            self.expect_word_ci("to")?;
            let value = self.parse_expr()?;
            return Ok(Statement::CommandChain(CommandChain {
                first: Pipeline {
                    stages: vec![SingleCommand {
                        kind: CommandKind::SetStructured { query, path, value },
                        redirections: Vec::new(),
                    }],
                },
                rest: Vec::new(),
                in_background: false,
            }));
        }

        // `set config key "<path>" to <val>`
        if self.peek_word_ci("config") && self.peek_n_word_ci(1, "key") {
            self.advance(); // config
            self.advance(); // key
            let key = self.parse_expr()?;
            self.expect_word_ci("to")?;
            let value = self.parse_expr()?;
            return Ok(Statement::SetConfigKey { key, value });
        }

        // `set environment VAR to VAL`
        if self.consume_word_ci("environment") || self.consume_word_ci("env") {
            let _ = self.consume_word_ci("variable");
            let name = self.expect_ident()?;
            self.expect_word_ci("to")?;
            let value = self.parse_expr()?;
            return Ok(Statement::ExportEnv { name, value });
        }

        // `set item <idx> of <target> to <val>`
        if self.consume_word_ci("item") {
            let index = self.parse_expr()?;
            if !self.consume_word_ci("of") && !self.consume_word_ci("in") {
                bail!("Expected 'of' or 'in' after item index in 'set item'");
            }
            self.skip_fillers();
            let target = self.expect_ident()?;
            self.expect_word_ci("to")?;
            let value = self.parse_expr()?;
            return Ok(Statement::SetIndex {
                target,
                index,
                value,
            });
        }

        // `set key <k> in/of <target> to <val>`
        if self.consume_word_ci("key") {
            let index = self.parse_expr()?;
            if !self.consume_word_ci("in") && !self.consume_word_ci("of") {
                bail!("Expected 'in' or 'of' after key in 'set key'");
            }
            self.skip_fillers();
            let target = self.expect_ident()?;
            self.expect_word_ci("to")?;
            let value = self.parse_expr()?;
            return Ok(Statement::SetIndex {
                target,
                index,
                value,
            });
        }

        // Allow variable names (even if named after non-reserved words; skip `the` before variable name already done)
        let _ = self.consume_word_ci("variable");
        let name = self.expect_ident()?;

        // Check `set arr[idx] to val`
        if matches!(self.peek().kind, TokenKind::LBracket) {
            self.advance();
            let index = self.parse_expr()?;
            if !matches!(self.peek().kind, TokenKind::RBracket) {
                bail!("Expected ']' in indexed assignment");
            }
            self.advance();
            self.expect_word_ci("to")?;
            let value = self.parse_expr()?;
            return Ok(Statement::SetIndex {
                target: name,
                index,
                value,
            });
        }

        if !self.consume_word_ci("to") && !self.consume_word_ci("as") {
            let t = self.peek();
            bail!(
                "Expected 'to' in set statement at line {}, col {}, found {:?}",
                t.line,
                t.col,
                t.kind
            );
        }
        let value = self.parse_expr()?;
        Ok(Statement::SetVar { name, value })
    }

    fn parse_append_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("append")?;
        let value = self.parse_expr()?;
        self.expect_word_ci("to")?;
        self.skip_fillers();
        let target = self.expect_ident()?;
        Ok(Statement::AppendList { target, value })
    }

    fn parse_export_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("export")?;
        self.skip_fillers();
        let _ = self.consume_word_ci("environment");
        let _ = self.consume_word_ci("variable");
        let name = self.expect_ident()?;
        if !self.consume_word_ci("as") && !self.consume_word_ci("to") {
            bail!("Expected 'as' or 'to' after variable name in 'export'");
        }
        let value = self.parse_expr()?;
        Ok(Statement::ExportEnv { name, value })
    }

    fn parse_if_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("if")?;
        let first_cond = self.parse_condition()?;
        let _ = self.consume_word_ci("then");
        let _ = self.consume_word_ci("do");

        let first_body = self.parse_block_until(&["else", "end"])?;
        let mut branches = vec![(first_cond, first_body)];
        let mut else_branch = None;

        while self.consume_word_ci("else") {
            if self.consume_word_ci("if") {
                let cond = self.parse_condition()?;
                let _ = self.consume_word_ci("then");
                let _ = self.consume_word_ci("do");
                let body = self.parse_block_until(&["else", "end"])?;
                branches.push((cond, body));
            } else {
                let _ = self.consume_word_ci("do");
                let body = self.parse_block_until(&["end"])?;
                else_branch = Some(body);
                break;
            }
        }

        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("if");
        Ok(Statement::If {
            branches,
            else_branch,
        })
    }

    fn parse_for_each_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("for")?;
        let _ = self.consume_word_ci("each");
        self.skip_fillers();
        let first_var = self.expect_ident()?;
        let (key_var, item_var) = if matches!(self.peek().kind, TokenKind::Comma) {
            self.advance();
            let val_var = self.expect_ident()?;
            (Some(first_var), val_var)
        } else {
            (None, first_var)
        };
        self.expect_word_ci("in")?;
        let iterable = self.parse_expr()?;
        let mut progress_label = None;
        if self.consume_word_ci("with") {
            let _ = self.consume_word_ci("progress");
            let _ = self.consume_word_ci("bar");
            progress_label = Some(self.parse_expr()?);
        }
        let _ = self.consume_word_ci("do");
        let body = self.parse_block_until(&["end"])?;
        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("for");
        Ok(Statement::ForEach {
            key_var,
            item_var,
            iterable,
            progress_label,
            body,
        })
    }

    fn parse_ask_statement(&mut self) -> Result<Statement> {
        self.advance(); // ask
        let secret = self.consume_word_ci("secret") || self.consume_word_ci("password");
        let prompt = self.parse_expr()?;
        let default = if self.consume_word_ci("default") {
            Some(self.parse_expr()?)
        } else {
            None
        };
        if self.consume_word_ci("saving") {
            let _ = self.consume_word_ci("to");
        } else {
            let _ = self.consume_word_ci("into");
            let _ = self.consume_word_ci("to");
        }
        let target_var = self.expect_ident()?;
        Ok(Statement::AskPrompt {
            prompt,
            default,
            secret,
            target_var,
        })
    }

    fn parse_confirm_statement(&mut self) -> Result<Statement> {
        self.advance(); // confirm
        let prompt = self.parse_expr()?;
        let mut default_yes = true;
        if self.consume_word_ci("default") {
            if self.consume_word_ci("no") || self.consume_word_ci("false") {
                default_yes = false;
            } else {
                let _ = self.consume_word_ci("yes") || self.consume_word_ci("true");
                default_yes = true;
            }
        }
        if self.consume_word_ci("saving") {
            let _ = self.consume_word_ci("to");
        } else {
            let _ = self.consume_word_ci("into");
            let _ = self.consume_word_ci("to");
        }
        let target_var = self.expect_ident()?;
        Ok(Statement::ConfirmPrompt {
            prompt,
            default_yes,
            target_var,
        })
    }

    fn parse_choose_statement(&mut self) -> Result<Statement> {
        self.advance(); // choose
        let _ = self.consume_word_ci("one");
        let _ = self.consume_word_ci("from");
        let options = self.parse_expr()?;
        let prompt = if self.consume_word_ci("with") {
            let _ = self.consume_word_ci("prompt");
            Some(self.parse_expr()?)
        } else {
            None
        };
        if self.consume_word_ci("saving") {
            let _ = self.consume_word_ci("to");
        } else {
            let _ = self.consume_word_ci("into");
            let _ = self.consume_word_ci("to");
        }
        let target_var = self.expect_ident()?;
        Ok(Statement::ChoosePrompt {
            options,
            prompt,
            target_var,
        })
    }

    fn parse_spinner_statement(&mut self) -> Result<Statement> {
        self.advance(); // with
        self.advance(); // spinner
        let message = self.parse_expr()?;
        let _ = self.consume_word_ci("run");
        let pipeline = self.parse_pipeline()?;
        Ok(Statement::WithSpinner { message, pipeline })
    }

    fn parse_test_statement(&mut self) -> Result<Statement> {
        self.advance(); // test
        let name = self.parse_expr()?;
        let _ = self.consume_word_ci("do");
        let body = self.parse_block_until(&["end"])?;
        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("test");
        Ok(Statement::TestBlock { name, body })
    }

    fn parse_assert_statement(&mut self) -> Result<Statement> {
        self.advance(); // assert
        let condition = self.parse_condition()?;
        let message = if self.consume_word_ci("with") {
            let _ = self.consume_word_ci("message");
            Some(self.parse_expr()?)
        } else {
            None
        };
        Ok(Statement::Assert { condition, message })
    }

    fn parse_listen_server_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("listen")?;
        let mut port = None;
        if self.consume_word_ci("on") {
            let _ = self.consume_word_ci("port");
            port = Some(self.parse_expr()?);
        } else if self.consume_word_ci("port") {
            port = Some(self.parse_expr()?);
        }
        let _ = self.consume_word_ci("do");
        let mut routes = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_eof() {
                let t = self.peek();
                bail!(
                    "Unterminated 'listen' block (expected 'end') at line {}, col {}",
                    t.line,
                    t.col
                );
            }
            if self.peek_word_ci("end") {
                self.advance();
                let _ = self.consume_word_ci("listen");
                break;
            }
            if self.consume_word_ci("when") {
                let method = self.expect_ident()?.to_ascii_uppercase();
                let path = match self.parse_arg_expr()? {
                    Expr::InterpolatedString(s) | Expr::RawString(s) | Expr::BareWord(s) | Expr::Var(s) => s,
                    other => bail!("Expected HTTP route path string after 'when {}', found {:?}", method, other),
                };
                let mut body_var = None;
                if self.consume_word_ci("saving") {
                    let _ = self.consume_word_ci("body");
                    let _ = self.consume_word_ci("to");
                    let _ = self.consume_word_ci("into");
                    body_var = Some(self.expect_ident()?);
                }
                let _ = self.consume_word_ci("do");
                let body = self.parse_block_until(&["end"])?;
                self.expect_word_ci("end")?;
                routes.push(HttpRoute {
                    method,
                    path,
                    body_var,
                    body,
                });
            } else {
                let t = self.peek();
                bail!(
                    "Expected route (`when get \"/path\" do ... end`) or `end` inside `listen` block at line {}, col {}",
                    t.line,
                    t.col
                );
            }
        }
        Ok(Statement::ListenServer { port, routes })
    }

    fn parse_http_respond_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("respond")?;
        let _ = self.consume_word_ci("with");
        let kind = if self.consume_word_ci("json") {
            HttpResponseKind::Json
        } else {
            let _ = self.consume_word_ci("text");
            HttpResponseKind::Text
        };
        let expr = self.parse_expr()?;
        Ok(Statement::HttpRespond { kind, expr })
    }

    fn parse_while_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("while")?;
        let condition = self.parse_condition()?;
        let _ = self.consume_word_ci("do");
        let body = self.parse_block_until(&["end"])?;
        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("while");
        Ok(Statement::While { condition, body })
    }

    fn parse_repeat_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("repeat")?;
        let count = self.parse_expr()?;
        let _ = self.consume_word_ci("times");
        let _ = self.consume_word_ci("time");
        let _ = self.consume_word_ci("do");
        let body = self.parse_block_until(&["end"])?;
        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("repeat");
        Ok(Statement::Repeat { count, body })
    }

    fn parse_try_statement(&mut self) -> Result<Statement> {
        self.expect_word_ci("try")?;
        let _ = self.consume_word_ci("do");
        let try_body = self.parse_block_until(&["on_error", "end"])?;
        let mut error_var = None;
        let mut catch_body = Vec::new();
        if self.consume_word_ci("on") {
            self.expect_word_ci("error")?;
            if self.consume_word_ci("as") || self.consume_word_ci("with") {
                error_var = Some(self.expect_ident()?);
            }
            let _ = self.consume_word_ci("do");
            catch_body = self.parse_block_until(&["end"])?;
        }
        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("try");
        Ok(Statement::TryCatch {
            try_body,
            error_var,
            catch_body,
        })
    }

    fn parse_define_function(&mut self) -> Result<Statement> {
        if self.consume_word_ci("define") {
            self.skip_fillers();
            let _ = self.consume_word_ci("function");
            let _ = self.consume_word_ci("command");
        } else {
            self.expect_word_ci("function")?;
        }
        let name = self.expect_ident()?;
        let mut params = Vec::new();
        if self.consume_word_ci("with") || self.consume_word_ci("taking") {
            let _ = self.consume_word_ci("parameters");
            let _ = self.consume_word_ci("arguments");
            loop {
                params.push(self.expect_ident()?);
                if matches!(self.peek().kind, TokenKind::Comma) {
                    self.advance();
                } else if self.consume_word_ci("and") {
                    continue;
                } else {
                    break;
                }
            }
        } else if matches!(self.peek().kind, TokenKind::LParen) {
            self.advance();
            while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                params.push(self.expect_ident()?);
                if matches!(self.peek().kind, TokenKind::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
            if matches!(self.peek().kind, TokenKind::RParen) {
                self.advance();
            }
        }
        let _ = self.consume_word_ci("do");
        let body = self.parse_block_until(&["end"])?;
        self.expect_word_ci("end")?;
        let _ = self.consume_word_ci("define");
        let _ = self.consume_word_ci("function");
        Ok(Statement::DefineFunction { name, params, body })
    }

    fn parse_on_signal(&mut self) -> Result<Statement> {
        self.expect_word_ci("on")?;
        let mut events = Vec::new();
        loop {
            if self.consume_word_ci("cancel") || self.consume_word_ci("interrupt") {
                if !events.contains(&TrapEvent::Cancel) {
                    events.push(TrapEvent::Cancel);
                }
            } else if self.consume_word_ci("exit") {
                if !events.contains(&TrapEvent::Exit) {
                    events.push(TrapEvent::Exit);
                }
            } else {
                let t = self.peek();
                bail!(
                    "Expected 'cancel' or 'exit' in signal trap at line {}, col {}",
                    t.line,
                    t.col
                );
            }
            if !self.consume_word_ci("or") && !self.consume_word_ci("and") {
                break;
            }
        }
        let _ = self.consume_word_ci("do");
        let body = self.parse_block_until(&["end"])?;
        self.expect_word_ci("end")?;
        Ok(Statement::OnSignal { events, body })
    }

    // -------------------------------------------------------------------------
    // Conditions (`if`, `while`)
    // -------------------------------------------------------------------------

    pub fn parse_condition(&mut self) -> Result<Condition> {
        self.parse_or_condition()
    }

    fn parse_or_condition(&mut self) -> Result<Condition> {
        let mut left = self.parse_and_condition()?;
        while self.peek_word_ci("or") && !self.is_chain_or_if_that_fails() {
            self.advance();
            let right = self.parse_and_condition()?;
            left = Condition::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and_condition(&mut self) -> Result<Condition> {
        let mut left = self.parse_not_condition()?;
        while self.peek_word_ci("and") && !self.is_chain_and_if_that_succeeds() {
            self.advance();
            let right = self.parse_not_condition()?;
            left = Condition::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_not_condition(&mut self) -> Result<Condition> {
        self.skip_fillers();
        if self.consume_word_ci("not") {
            let inner = self.parse_not_condition()?;
            return Ok(Condition::Not(Box::new(inner)));
        }
        self.parse_primary_condition()
    }

    fn parse_primary_condition(&mut self) -> Result<Condition> {
        self.skip_fillers();

        // `file "foo" exists` / `directory "bar" exists` / `path "baz" exists`
        if (self.peek_word_ci("file")
            || self.peek_word_ci("directory")
            || self.peek_word_ci("folder")
            || self.peek_word_ci("path"))
            && !self.peek_n_word_ci(1, "equals")
            && !self.peek_n_word_ci(1, "is")
        {
            let saved = self.pos;
            let kw = self.expect_ident()?.to_ascii_lowercase();
            let kind = match kw.as_str() {
                "file" => PathCheckKind::File,
                "directory" | "folder" => PathCheckKind::Directory,
                _ => PathCheckKind::Any,
            };
            if let Ok(path) = self.parse_expr() {
                if self.consume_word_ci("exists") {
                    return Ok(Condition::PathExists { kind, path });
                }
                if self.consume_word_ci("does")
                    && self.consume_word_ci("not")
                    && self.consume_word_ci("exist")
                {
                    return Ok(Condition::Not(Box::new(Condition::PathExists {
                        kind,
                        path,
                    })));
                }
            }
            self.pos = saved;
        }

        let left = self.parse_expr()?;

        // `<expr> exists`
        if self.consume_word_ci("exists") {
            return Ok(Condition::PathExists {
                kind: PathCheckKind::Any,
                path: left,
            });
        }

        // Symbolic comparison operators
        if let Some((op, negated, right)) = self.try_parse_comparison_tail()? {
            let cond = Condition::Compare { left, op, right };
            return Ok(if negated {
                Condition::Not(Box::new(cond))
            } else {
                cond
            });
        }

        if self.consume_word_ci("does") && self.consume_word_ci("not") && self.consume_word_ci("exist")
        {
            return Ok(Condition::Not(Box::new(Condition::PathExists {
                kind: PathCheckKind::Any,
                path: left,
            })));
        }

        Ok(Condition::Truthy(left))
    }

    fn try_parse_comparison_tail(&mut self) -> Result<Option<(CompareOp, bool, Expr)>> {
        let sym_op = match self.peek().kind {
            TokenKind::EqEq => Some(CompareOp::Eq),
            TokenKind::BangEq => Some(CompareOp::NotEq),
            TokenKind::Gt => Some(CompareOp::Gt),
            TokenKind::GtEq => Some(CompareOp::Gte),
            TokenKind::Lt => Some(CompareOp::Lt),
            TokenKind::LtEq => Some(CompareOp::Lte),
            _ => None,
        };
        if let Some(op) = sym_op {
            self.advance();
            let right = self.parse_expr()?;
            return Ok(Some((op, false, right)));
        }

        if self.consume_word_ci("equals") || self.consume_word_ci("equal") {
            let _ = self.consume_word_ci("to");
            let right = self.parse_expr()?;
            return Ok(Some((CompareOp::Eq, false, right)));
        }

        if self.peek_word_ci("does") && self.peek_n_word_ci(1, "not") {
            if self.peek_n_word_ci(2, "equal") {
                self.advance();
                self.advance();
                self.advance();
                let right = self.parse_expr()?;
                return Ok(Some((CompareOp::NotEq, false, right)));
            }
            if self.peek_n_word_ci(2, "contain") {
                self.advance();
                self.advance();
                self.advance();
                let right = self.parse_expr()?;
                return Ok(Some((CompareOp::Contains, true, right)));
            }
        }

        if self.consume_word_ci("contains") {
            let right = self.parse_expr()?;
            return Ok(Some((CompareOp::Contains, false, right)));
        }

        if self.consume_word_ci("starts") && self.consume_word_ci("with") {
            let right = self.parse_expr()?;
            return Ok(Some((CompareOp::StartsWith, false, right)));
        }

        if self.consume_word_ci("ends") && self.consume_word_ci("with") {
            let right = self.parse_expr()?;
            return Ok(Some((CompareOp::EndsWith, false, right)));
        }

        if self.consume_word_ci("is") {
            let negated = self.consume_word_ci("not");
            if self.consume_word_ci("greater") || self.consume_word_ci("more") {
                let _ = self.consume_word_ci("than");
                let mut op = CompareOp::Gt;
                if self.consume_word_ci("or") && self.consume_word_ci("equal") {
                    let _ = self.consume_word_ci("to");
                    op = CompareOp::Gte;
                }
                let right = self.parse_expr()?;
                return Ok(Some((op, negated, right)));
            }
            if self.consume_word_ci("less") || self.consume_word_ci("fewer") {
                let _ = self.consume_word_ci("than");
                let mut op = CompareOp::Lt;
                if self.consume_word_ci("or") && self.consume_word_ci("equal") {
                    let _ = self.consume_word_ci("to");
                    op = CompareOp::Lte;
                }
                let right = self.parse_expr()?;
                return Ok(Some((op, negated, right)));
            }
            if self.consume_word_ci("equal") {
                let _ = self.consume_word_ci("to");
            }
            let right = self.parse_expr()?;
            return Ok(Some((
                if negated {
                    CompareOp::NotEq
                } else {
                    CompareOp::Eq
                },
                false,
                right,
            )));
        }

        Ok(None)
    }

    fn parse_where_clause_parts(&mut self) -> Result<(String, CompareOp, Expr)> {
        self.skip_fillers();
        let field = self.expect_ident()?;
        let Some((op, negated, val)) = self.try_parse_comparison_tail()? else {
            bail!(
                "Expected comparison operator after field '{}' in 'where' clause",
                field
            );
        };
        let effective_op = if negated {
            match op {
                CompareOp::Eq => CompareOp::NotEq,
                CompareOp::NotEq => CompareOp::Eq,
                CompareOp::Gt => CompareOp::Lte,
                CompareOp::Gte => CompareOp::Lt,
                CompareOp::Lt => CompareOp::Gte,
                CompareOp::Lte => CompareOp::Gt,
                other => other,
            }
        } else {
            op
        };
        Ok((field, effective_op, val))
    }

    // -------------------------------------------------------------------------
    // Command Chains, Pipelines (`then`), Redirections, and English Verbs
    // -------------------------------------------------------------------------

    fn is_chain_and_if_that_succeeds(&self) -> bool {
        // `and if that succeeds` or `and if it succeeds`
        self.peek_word_ci("and")
            && self.peek_n_word_ci(1, "if")
            && (self.peek_n_word_ci(2, "that") || self.peek_n_word_ci(2, "it"))
            && self.peek_n_word_ci(3, "succeeds")
    }

    fn is_chain_or_if_that_fails(&self) -> bool {
        // `or if that fails` or `or if it fails`
        self.peek_word_ci("or")
            && self.peek_n_word_ci(1, "if")
            && (self.peek_n_word_ci(2, "that") || self.peek_n_word_ci(2, "it"))
            && self.peek_n_word_ci(3, "fails")
    }

    fn is_in_background_clause(&self) -> bool {
        if self.peek_word_ci("in") {
            if self.peek_n_word_ci(1, "background") {
                return true;
            }
            if self.peek_n_word_ci(1, "the") && self.peek_n_word_ci(2, "background") {
                return true;
            }
        }
        false
    }

    fn is_redirection_start(&self) -> bool {
        // `saving [the] output/errors to ...`
        // `appending [the] output/errors to ...`
        // `merging [the] errors into [the] output`
        // `reading [the] input from ...`
        if self.peek_word_ci("saving") {
            let offset = if self.peek_n_word_ci(1, "the") { 2 } else { 1 };
            return self.peek_n_word_ci(offset, "output")
                || self.peek_n_word_ci(offset, "errors")
                || self.peek_n_word_ci(offset, "error");
        }
        if self.peek_word_ci("appending")
            || self.peek_word_ci("merging")
            || self.peek_word_ci("reading")
        {
            return true;
        }
        false
    }

    /// Returns true if the current token ends a command's arguments (newline, EOF,
    /// `then` pipe, redirection, short-circuit chain, `in background`, or block `end`/`else`).
    fn is_command_boundary(&self) -> bool {
        if self.is_stmt_end() {
            return true;
        }
        if self.peek_word_ci("then") {
            return true;
        }
        if self.is_redirection_start()
            || self.is_chain_and_if_that_succeeds()
            || self.is_chain_or_if_that_fails()
            || self.is_in_background_clause()
        {
            return true;
        }
        if self.stop_on_comparison {
            if matches!(
                self.peek().kind,
                TokenKind::EqEq
                    | TokenKind::BangEq
                    | TokenKind::Gt
                    | TokenKind::GtEq
                    | TokenKind::Lt
                    | TokenKind::LtEq
            ) {
                return true;
            }
            if let TokenKind::Word(w) = &self.peek().kind {
                let l = w.to_ascii_lowercase();
                if matches!(
                    l.as_str(),
                    "equals"
                        | "equal"
                        | "contains"
                        | "starts"
                        | "ends"
                        | "is"
                        | "does"
                        | "and"
                        | "or"
                ) {
                    return true;
                }
            }
        }
        false
    }

    pub fn parse_command_chain(&mut self) -> Result<CommandChain> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();

        loop {
            if self.is_chain_and_if_that_succeeds() {
                self.advance(); // and
                self.advance(); // if
                self.advance(); // that/it
                self.advance(); // succeeds
                let next_pipe = self.parse_pipeline()?;
                rest.push((ChainOp::AndIfSucceeds, next_pipe));
            } else if self.is_chain_or_if_that_fails() {
                self.advance(); // or
                self.advance(); // if
                self.advance(); // that/it
                self.advance(); // fails
                let next_pipe = self.parse_pipeline()?;
                rest.push((ChainOp::OrIfFails, next_pipe));
            } else {
                break;
            }
        }

        let mut in_background = false;
        if self.is_in_background_clause() {
            self.advance(); // in
            self.skip_fillers();
            self.expect_word_ci("background")?;
            in_background = true;
        }

        Ok(CommandChain {
            first,
            rest,
            in_background,
        })
    }

    pub fn parse_pipeline(&mut self) -> Result<Pipeline> {
        let mut stages = vec![self.parse_single_command()?];
        while self.consume_word_ci("then") || self.peek_word_ci("where") {
            stages.push(self.parse_single_command()?);
        }
        Ok(Pipeline { stages })
    }

    fn parse_redirections(&mut self) -> Result<Vec<Redirection>> {
        let mut redirs = Vec::new();
        while self.is_redirection_start() {
            if self.consume_word_ci("saving") {
                self.skip_fillers();
                if self.consume_word_ci("output") {
                    self.expect_word_ci("to")?;
                    redirs.push(Redirection::SaveOutput(self.parse_arg_expr()?));
                } else if self.consume_word_ci("errors") || self.consume_word_ci("error") {
                    self.expect_word_ci("to")?;
                    redirs.push(Redirection::SaveErrors(self.parse_arg_expr()?));
                } else {
                    bail!("Expected 'output' or 'errors' after 'saving'");
                }
            } else if self.consume_word_ci("appending") {
                self.skip_fillers();
                if self.consume_word_ci("output") {
                    self.expect_word_ci("to")?;
                    redirs.push(Redirection::AppendOutput(self.parse_arg_expr()?));
                } else if self.consume_word_ci("errors") || self.consume_word_ci("error") {
                    self.expect_word_ci("to")?;
                    redirs.push(Redirection::AppendErrors(self.parse_arg_expr()?));
                } else {
                    bail!("Expected 'output' or 'errors' after 'appending'");
                }
            } else if self.consume_word_ci("merging") {
                self.skip_fillers();
                if !self.consume_word_ci("errors") && !self.consume_word_ci("error") {
                    bail!("Expected 'errors' after 'merging'");
                }
                if !self.consume_word_ci("into") && !self.consume_word_ci("with") {
                    bail!("Expected 'into' after 'merging errors'");
                }
                self.skip_fillers();
                self.expect_word_ci("output")?;
                redirs.push(Redirection::MergeErrorsIntoOutput);
            } else if self.consume_word_ci("reading") {
                self.skip_fillers();
                self.expect_word_ci("input")?;
                self.expect_word_ci("from")?;
                redirs.push(Redirection::ReadInput(self.parse_arg_expr()?));
            }
        }
        Ok(redirs)
    }

    fn parse_single_command(&mut self) -> Result<SingleCommand> {
        self.skip_fillers();
        let kind = self.parse_command_kind()?;
        let redirections = self.parse_redirections()?;
        Ok(SingleCommand { kind, redirections })
    }

    fn parse_command_kind(&mut self) -> Result<CommandKind> {
        self.skip_fillers();
        let t = self.peek().clone();
        let word = match &t.kind {
            TokenKind::Word(w) => w.to_ascii_lowercase(),
            _ => {
                // e.g. `"./my-script.sh" arg1`
                let program = self.parse_arg_expr()?;
                let args = self.parse_remaining_raw_args()?;
                return Ok(CommandKind::External {
                    program,
                    args,
                    shell_string: false,
                });
            }
        };

        match word.as_str() {
            // `show "hello"` / `show contents of "file"` / `show current directory`
            "show" | "say" | "print" => {
                self.advance();
                self.skip_fillers();
                if self.peek_word_ci("current")
                    && self.peek_n_word_ci(1, "cluster")
                    && self.peek_n_word_ci(2, "context")
                {
                    self.advance();
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::K8sCurrentContext);
                }
                if self.peek_word_ci("current") && self.peek_n_word_ci(1, "directory") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::CurrentDirectory);
                }
                if self.peek_word_ci("contents") && self.peek_n_word_ci(1, "of") {
                    self.advance();
                    self.advance();
                    self.skip_fillers();
                    let _ = self.consume_word_ci("file");
                    let path = self.parse_expr()?;
                    return Ok(CommandKind::ReadFile { path });
                }
                if self.consume_word_ci("jobs") {
                    return Ok(CommandKind::Jobs);
                }
                if self.peek_word_ci("open") && self.peek_n_word_ci(1, "ports") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowOpenPorts);
                }
                if self.peek_word_ci("current") && self.peek_n_word_ci(1, "timestamp") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowTimestamp);
                }
                if self.consume_word_ci("timestamp") {
                    return Ok(CommandKind::ShowTimestamp);
                }
                if self.peek_word_ci("local") && self.peek_n_word_ci(1, "ip") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowLocalIp);
                }
                if self.peek_word_ci("public") && self.peek_n_word_ci(1, "ip") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowPublicIp);
                }
                if self.consume_word_ci("details") {
                    let _ = self.consume_word_ci("for");
                    let _ = self.consume_word_ci("of");
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::ShowDetails { path });
                }
                if self.peek_word_ci("folder") && self.peek_n_word_ci(1, "size") {
                    self.advance();
                    self.advance();
                    let _ = self.consume_word_ci("of");
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::ShowFolderSize { path });
                }
                if self.peek_word_ci("network") && self.peek_n_word_ci(1, "interfaces") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowNetworkInterfaces);
                }
                if self.peek_word_ci("current") && self.peek_n_word_ci(1, "user") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowCurrentUser);
                }
                if self.peek_word_ci("system") && self.peek_n_word_ci(1, "uptime") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowSystemUptime);
                }
                if self.peek_word_ci("kernel") && self.peek_n_word_ci(1, "version") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowKernelVersion);
                }
                if self.peek_word_ci("repository") && self.peek_n_word_ci(1, "status") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::GitStatus);
                }
                if self.peek_word_ci("commit") && self.peek_n_word_ci(1, "history") {
                    self.advance();
                    self.advance();
                    let limit = if self.consume_word_ci("last") {
                        Some(self.parse_expr()?)
                    } else if !self.is_command_boundary() {
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::GitHistory { limit });
                }
                if self.peek_word_ci("logs") {
                    self.advance();
                    let _ = self.consume_word_ci("for");
                    if self.consume_word_ci("pod") {
                        let name = self.parse_arg_expr()?;
                        let mut namespace = None;
                        let mut tail = None;
                        loop {
                            if self.is_command_boundary() {
                                break;
                            }
                            if self.consume_word_ci("in") {
                                let _ = self.consume_word_ci("namespace");
                                namespace = Some(self.parse_arg_expr()?);
                            } else if self.consume_word_ci("namespace") {
                                namespace = Some(self.parse_arg_expr()?);
                            } else if self.consume_word_ci("last") {
                                tail = Some(self.parse_expr()?);
                                let _ = self.consume_word_ci("lines");
                            } else {
                                break;
                            }
                        }
                        return Ok(CommandKind::K8sPodLogs {
                            name,
                            namespace,
                            tail,
                        });
                    }
                    let _ = self.consume_word_ci("container");
                    let name = self.parse_arg_expr()?;
                    return Ok(CommandKind::ContainerLogs { name });
                }
                if self.peek_word_ci("container") && self.peek_n_word_ci(1, "stats") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowContainerStats);
                }
                if self.peek_word_ci("stack") && self.peek_n_word_ci(1, "logs") {
                    self.advance();
                    self.advance();
                    let mut service = None;
                    let mut tail = None;
                    loop {
                        if self.is_command_boundary() {
                            break;
                        }
                        if self.consume_word_ci("for") {
                            service = Some(self.parse_arg_expr()?);
                        } else if self.consume_word_ci("last") {
                            tail = Some(self.parse_expr()?);
                            let _ = self.consume_word_ci("lines");
                        } else {
                            break;
                        }
                    }
                    return Ok(CommandKind::ComposeLogs { service, tail });
                }
                if self.peek_word_ci("block") && self.peek_n_word_ci(1, "devices") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowBlockDevices);
                }
                if self.peek_word_ci("usb") && self.peek_n_word_ci(1, "devices") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowUsbDevices);
                }
                if self.peek_word_ci("pci") && self.peek_n_word_ci(1, "devices") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowPciDevices);
                }
                if self.peek_word_ci("kernel") && self.peek_n_word_ci(1, "logs") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowKernelLogs);
                }
                if self.peek_word_ci("loaded") && self.peek_n_word_ci(1, "modules") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowLoadedModules);
                }
                if self.peek_word_ci("battery") {
                    self.advance();
                    let _ = self.consume_word_ci("status");
                    return Ok(CommandKind::ShowBatteryStatus);
                }
                if self.peek_word_ci("routing") && self.peek_n_word_ci(1, "table") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowRoutingTable);
                }
                if self.peek_word_ci("arp") && self.peek_n_word_ci(1, "table") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowArpTable);
                }
                if self.peek_word_ci("active") && self.peek_n_word_ci(1, "connections") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowActiveConnections);
                }
                if self.peek_word_ci("wifi") && self.peek_n_word_ci(1, "password") {
                    self.advance();
                    self.advance();
                    let _ = self.consume_word_ci("for");
                    let ssid = self.parse_arg_expr()?;
                    return Ok(CommandKind::ShowWifiPassword { ssid });
                }
                if self.peek_word_ci("file") && self.peek_n_word_ci(1, "type") {
                    self.advance();
                    self.advance();
                    let _ = self.consume_word_ci("of");
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::ShowFileType { path });
                }
                if self.peek_word_ci("open") && self.peek_n_word_ci(1, "files") {
                    self.advance();
                    self.advance();
                    let pid = if !self.is_command_boundary() && self.consume_word_ci("for") {
                        let _ = self.consume_word_ci("process");
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::ShowOpenFiles { pid });
                }
                if self.peek_word_ci("environment") && self.peek_n_word_ci(1, "variables") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowEnvironmentVariables);
                }
                if self.peek_word_ci("installed") && self.peek_n_word_ci(1, "apps") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ShowInstalledApps);
                }
                if self.consume_word_ci("calendar") {
                    return Ok(CommandKind::ShowCalendar);
                }
                if self.peek_word_ci("date")
                    && (self.peek_n_word_ci(1, "and") && self.peek_n_word_ci(2, "time")
                        || matches!(
                            self.peek_n(1).kind,
                            TokenKind::Newline | TokenKind::Eof
                        ))
                {
                    self.advance();
                    if self.consume_word_ci("and") {
                        let _ = self.consume_word_ci("time");
                    }
                    return Ok(CommandKind::ShowDateTime);
                }
                if self.consume_word_ci("weather") {
                    let _ = self.consume_word_ci("for");
                    let city = self.parse_arg_expr()?;
                    return Ok(CommandKind::ShowWeather { city });
                }
                let mut values = Vec::new();
                if !self.is_command_boundary() {
                    values.push(self.parse_expr()?);
                    while matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                        values.push(self.parse_expr()?);
                    }
                }
                Ok(CommandKind::Show { values })
            }

            // `find text "error" [in "app.log"] [ignoring case]`
            // (If `find` is NOT followed by `text`/`pattern`/`lines`, fall back to external `/usr/bin/find`!)
            "find" => {
                let saved = self.pos;
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("text") || self.consume_word_ci("pattern") {
                    let pattern = self.parse_expr()?;
                    let mut source = None;
                    let mut ignore_case = false;
                    loop {
                        if self.is_command_boundary() {
                            break;
                        }
                        if self.consume_word_ci("ignoring") {
                            self.expect_word_ci("case")?;
                            ignore_case = true;
                        } else if self.consume_word_ci("in") || self.consume_word_ci("from") {
                            if self.is_in_background_fallback_check() {
                                // oops, that was `in background`! rewind `in`
                                self.pos -= 1;
                                break;
                            }
                            self.skip_fillers();
                            let _ = self.consume_word_ci("file");
                            source = Some(self.parse_expr()?);
                        } else {
                            break;
                        }
                    }
                    return Ok(CommandKind::FindText {
                        pattern,
                        source,
                        ignore_case,
                    });
                }
                // `find files named "<pattern>" [in "<dir>"]` or `find files [in <dir>] [matching <glob>]`
                if self.consume_word_ci("files") {
                    if self.consume_word_ci("named") {
                        let pattern = self.parse_arg_expr()?;
                        let mut directory = None;
                        if (self.peek_word_ci("in") || self.peek_word_ci("inside"))
                            && !self.is_in_background_clause()
                        {
                            self.advance();
                            self.skip_fillers();
                            directory = Some(self.parse_arg_expr()?);
                        }
                        return Ok(CommandKind::FindFilesNamed { pattern, directory });
                    }
                    return self.parse_list_files_tail();
                }
                if self.consume_word_ci("command") {
                    let name = self.parse_arg_expr()?;
                    return Ok(CommandKind::FindCommand { name });
                }
                self.pos = saved;
                self.parse_external_fallback()
            }

            // `get processes [where ...]` / `get system info` / `get cpu usage` / `get memory usage` / `get disk usage` / `get drives` / `get event logs [where ...]`
            "get" if self.peek_n_word_ci(1, "processes") => {
                self.advance();
                self.advance();
                let filter = if self.consume_word_ci("where") {
                    Some(self.parse_where_clause_parts()?)
                } else {
                    None
                };
                Ok(CommandKind::GetProcesses { filter })
            }
            "get" if self.peek_n_word_ci(1, "system") && self.peek_n_word_ci(2, "info") => {
                self.advance();
                self.advance();
                self.advance();
                Ok(CommandKind::GetSystemInfo)
            }
            "get" if self.peek_n_word_ci(1, "cpu") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("usage");
                Ok(CommandKind::GetCpuUsage)
            }
            "get" if self.peek_n_word_ci(1, "memory") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("usage");
                Ok(CommandKind::GetMemoryUsage)
            }
            "get" if (self.peek_n_word_ci(1, "disk") || self.peek_n_word_ci(1, "drives")) => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("usage");
                Ok(CommandKind::GetDiskUsage)
            }
            "get" if self.peek_n_word_ci(1, "event") && self.peek_n_word_ci(2, "logs") => {
                self.advance();
                self.advance();
                self.advance();
                let filter = if self.consume_word_ci("where") {
                    Some(self.parse_where_clause_parts()?)
                } else {
                    None
                };
                Ok(CommandKind::GetEventLogs { filter })
            }
            "get" if self.peek_n_word_ci(1, "rows") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("from");
                let _ = self.consume_word_ci("database");
                let db_path = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("table");
                let table = self.parse_arg_expr()?;
                Ok(CommandKind::DbGetRows { db_path, table })
            }

            // `query json|yaml|toml|data "<path>" in "<file>"`
            "query"
                if self.peek_n_word_ci(1, "json")
                    || self.peek_n_word_ci(1, "yaml")
                    || self.peek_n_word_ci(1, "toml")
                    || self.peek_n_word_ci(1, "data") =>
            {
                self.advance();
                self.advance();
                let query = self.parse_expr()?;
                self.expect_word_ci("in")?;
                let path = self.parse_arg_expr()?;
                Ok(CommandKind::QueryStructured { query, path })
            }

            // `where <field> <op> <val>`
            "where" => {
                self.advance();
                let (field, op, value) = self.parse_where_clause_parts()?;
                Ok(CommandKind::WhereFilter { field, op, value })
            }

            // `select name, pid`
            "select" => {
                self.advance();
                self.skip_fillers();
                let mut fields = Vec::new();
                while !self.is_command_boundary() {
                    fields.push(self.expect_ident()?);
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                    }
                }
                if fields.is_empty() {
                    bail!("Expected one or more field names after 'select'");
                }
                Ok(CommandKind::SelectFields { fields })
            }

            // `as json` / `as table`
            "as" if self.peek_n_word_ci(1, "json") || self.peek_n_word_ci(1, "table") => {
                self.advance();
                if self.consume_word_ci("json") {
                    Ok(CommandKind::FormatAsJson)
                } else {
                    self.advance();
                    Ok(CommandKind::FormatAsTable)
                }
            }

            // `from json`
            "from" if self.peek_n_word_ci(1, "json") => {
                self.advance();
                self.advance();
                Ok(CommandKind::ParseFromJson)
            }

            // `sort by <field> [in reverse]` OR `sort lines [in reverse] [unique]`
            "sort" => {
                let saved = self.pos;
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("by") {
                    let field = self.expect_ident()?;
                    let mut reverse = false;
                    if self.consume_word_ci("reverse") || self.consume_word_ci("descending") {
                        reverse = true;
                    } else if self.peek_word_ci("in") && self.peek_n_word_ci(1, "reverse") {
                        self.advance();
                        self.advance();
                        reverse = true;
                    }
                    return Ok(CommandKind::SortByField { field, reverse });
                }
                if self.consume_word_ci("lines") || self.is_command_boundary() {
                    let mut reverse = false;
                    let mut unique = false;
                    loop {
                        if self.is_command_boundary() {
                            break;
                        }
                        if self.consume_word_ci("reverse")
                            || self.consume_word_ci("descending")
                        {
                            reverse = true;
                        } else if self.peek_word_ci("in") && self.peek_n_word_ci(1, "reverse") {
                            self.advance();
                            self.advance();
                            reverse = true;
                        } else if self.consume_word_ci("unique")
                            || self.consume_word_ci("uniquely")
                        {
                            unique = true;
                        } else {
                            break;
                        }
                    }
                    return Ok(CommandKind::SortLines { reverse, unique });
                }
                if self.consume_word_ci("command") {
                    let name = self.parse_arg_expr()?;
                    return Ok(CommandKind::FindCommand { name });
                }
                self.pos = saved;
                self.parse_external_fallback()
            }

            // `unique lines` / `deduplicate lines`
            "unique" | "deduplicate" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("lines");
                Ok(CommandKind::UniqueLines)
            }

            // `count code lines [in "<dir>"]` | `count [lines | words | bytes] [in <file>]`
            "count" => {
                self.advance();
                self.skip_fillers();
                if self.peek_word_ci("code") && self.peek_n_word_ci(1, "lines") {
                    self.advance();
                    self.advance();
                    let mut directory = None;
                    if !self.is_command_boundary()
                        && (self.peek_word_ci("in") || self.peek_word_ci("of"))
                        && !self.is_in_background_clause()
                    {
                        self.advance();
                        self.skip_fillers();
                        directory = Some(self.parse_arg_expr()?);
                    }
                    return Ok(CommandKind::CountCodeLines { directory });
                }
                let mode = if self.consume_word_ci("words") {
                    CountMode::Words
                } else if self.consume_word_ci("bytes") || self.consume_word_ci("characters") {
                    CountMode::Bytes
                } else {
                    let _ = self.consume_word_ci("lines");
                    CountMode::Lines
                };
                let mut source = None;
                if !self.is_command_boundary()
                    && (self.peek_word_ci("in") || self.peek_word_ci("of"))
                    && !self.is_in_background_clause()
                {
                    self.advance();
                    self.skip_fillers();
                    let _ = self.consume_word_ci("file");
                    source = Some(self.parse_expr()?);
                }
                Ok(CommandKind::Count { mode, source })
            }

            // `read [config key "<path>" | secret "<key>" | spreadsheet "<csv>" | json lines "<jsonl>" | [file] "app.log"]`
            "read" => {
                self.advance();
                self.skip_fillers();
                if self.peek_word_ci("config") && self.peek_n_word_ci(1, "key") {
                    self.advance();
                    self.advance();
                    let key = self.parse_expr()?;
                    return Ok(CommandKind::ReadConfigKey { key });
                }
                if self.consume_word_ci("secret") {
                    let key = self.parse_expr()?;
                    return Ok(CommandKind::ReadSecret { key });
                }
                if self.consume_word_ci("spreadsheet") || self.consume_word_ci("csv") {
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::ReadSpreadsheet { path });
                }
                if self.peek_word_ci("json") && self.peek_n_word_ci(1, "lines") {
                    self.advance();
                    self.advance();
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::ReadJsonLines { path });
                }
                let _ = self.consume_word_ci("file");
                let path = self.parse_expr()?;
                Ok(CommandKind::ReadFile { path })
            }

            // `first 10 lines [of "app.log"]` / `last 10 lines [of "app.log"]`
            "first" | "last" => {
                let is_first = word == "first";
                self.advance();
                let count = self.parse_expr()?;
                let _ = self.consume_word_ci("lines");
                let _ = self.consume_word_ci("line");
                let mut source = None;
                if !self.is_command_boundary()
                    && (self.peek_word_ci("of")
                        || self.peek_word_ci("in")
                        || self.peek_word_ci("from"))
                    && !self.is_in_background_clause()
                {
                    self.advance();
                    self.skip_fillers();
                    let _ = self.consume_word_ci("file");
                    source = Some(self.parse_expr()?);
                }
                if is_first {
                    Ok(CommandKind::FirstLines { count, source })
                } else {
                    Ok(CommandKind::LastLines { count, source })
                }
            }

            // `replace pattern "<english_pattern>" with "<replacement>"`
            // `replace text "foo" with "bar" [in "file.txt"]`
            "replace" => {
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("pattern") {
                    let pattern = self.parse_expr()?;
                    self.expect_word_ci("with")?;
                    let replacement = self.parse_expr()?;
                    return Ok(CommandKind::ReplacePattern {
                        pattern,
                        replacement,
                    });
                }
                let _ = self.consume_word_ci("text");
                let pattern = self.parse_expr()?;
                self.expect_word_ci("with")?;
                let replacement = self.parse_expr()?;
                let mut source = None;
                if !self.is_command_boundary()
                    && (self.peek_word_ci("in") || self.peek_word_ci("from"))
                    && !self.is_in_background_clause()
                {
                    self.advance();
                    self.skip_fillers();
                    let _ = self.consume_word_ci("file");
                    source = Some(self.parse_expr()?);
                }
                Ok(CommandKind::ReplaceText {
                    pattern,
                    replacement,
                    source,
                })
            }

            // `list [projects | snapshots | bookmarks | notes | files | jobs | config keys | scheduled tasks]`
            "list" => {
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("projects") {
                    let mut directory = None;
                    if !self.is_command_boundary()
                        && (self.peek_word_ci("in") || self.peek_word_ci("inside"))
                        && !self.is_in_background_clause()
                    {
                        self.advance();
                        self.skip_fillers();
                        directory = Some(self.parse_arg_expr()?);
                    }
                    return Ok(CommandKind::ListProjects { directory });
                }
                if self.consume_word_ci("snapshots") {
                    return Ok(CommandKind::ListSnapshots);
                }
                if self.consume_word_ci("bookmarks") {
                    return Ok(CommandKind::ListBookmarks);
                }
                if self.consume_word_ci("notes") {
                    let tag = if !self.is_command_boundary() && self.consume_word_ci("tagged") {
                        Some(self.parse_arg_expr()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::ListNotes { tag });
                }
                if self.consume_word_ci("jobs") {
                    return Ok(CommandKind::Jobs);
                }
                if self.peek_word_ci("config") && self.peek_n_word_ci(1, "keys") {
                    self.advance();
                    self.advance();
                    let mut prefix = None;
                    if !self.is_command_boundary()
                        && (self.consume_word_ci("under") || self.consume_word_ci("in"))
                    {
                        prefix = Some(self.parse_expr()?);
                    }
                    return Ok(CommandKind::ListConfigKeys { prefix });
                }
                if self.peek_word_ci("scheduled") && self.peek_n_word_ci(1, "tasks") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ListScheduledTasks);
                }
                if self.peek_word_ci("path") && self.peek_n_word_ci(1, "entries") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ListPathEntries);
                }
                if self.peek_word_ci("running") && self.peek_n_word_ci(1, "containers") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ListContainers { all: false });
                }
                if self.peek_word_ci("all") && self.peek_n_word_ci(1, "containers") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ListContainers { all: true });
                }
                if self.peek_word_ci("container") && self.peek_n_word_ci(1, "images") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::ListContainerImages);
                }
                if self.peek_word_ci("cluster") && self.peek_n_word_ci(1, "pods") {
                    self.advance();
                    self.advance();
                    let namespace = if !self.is_command_boundary()
                        && (self.consume_word_ci("in") || self.peek_word_ci("namespace"))
                    {
                        let _ = self.consume_word_ci("namespace");
                        Some(self.parse_arg_expr()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::K8sListPods { namespace });
                }
                if self.peek_word_ci("cluster") && self.peek_n_word_ci(1, "services") {
                    self.advance();
                    self.advance();
                    let namespace = if !self.is_command_boundary()
                        && (self.consume_word_ci("in") || self.peek_word_ci("namespace"))
                    {
                        let _ = self.consume_word_ci("namespace");
                        Some(self.parse_arg_expr()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::K8sListServices { namespace });
                }
                let _ = self.consume_word_ci("files");
                self.parse_list_files_tail()
            }

            // `change directory [to <path>]` / `change permissions of "<p>" to "<m>"` / `change owner of "<p>" to "<u>"`
            "change" if self.peek_n_word_ci(1, "permissions") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("of");
                let path = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let mode = self.parse_arg_expr()?;
                Ok(CommandKind::ChangePermissions { path, mode })
            }
            "change" if self.peek_n_word_ci(1, "owner") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("of");
                let path = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let owner = self.parse_arg_expr()?;
                Ok(CommandKind::ChangeOwner { path, owner })
            }
            "change" if self.peek_n_word_ci(1, "directory") || self.peek_n_word_ci(1, "folder") => {
                self.advance();
                self.advance();
                let mut path = None;
                if !self.is_command_boundary() {
                    let _ = self.consume_word_ci("to");
                    self.skip_fillers();
                    path = Some(self.parse_arg_expr()?);
                }
                Ok(CommandKind::ChangeDirectory { path })
            }
            "go" if self.peek_n_word_ci(1, "to") => {
                self.advance();
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("directory");
                let _ = self.consume_word_ci("folder");
                let path = Some(self.parse_arg_expr()?);
                Ok(CommandKind::ChangeDirectory { path })
            }
            "cd" => {
                self.advance();
                let path = if self.is_command_boundary() {
                    None
                } else {
                    Some(self.parse_arg_expr()?)
                };
                Ok(CommandKind::ChangeDirectory { path })
            }
            "current" if self.peek_n_word_ci(1, "directory") => {
                self.advance();
                self.advance();
                Ok(CommandKind::CurrentDirectory)
            }

            // `make directory "build"` / `make "<file>" executable` / `create directory "build"` / `create file "a.txt"`
            "make" | "create" => {
                let saved = self.pos;
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("directory") || self.consume_word_ci("folder") {
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::MakeDirectory { path });
                }
                if word == "create" && self.peek_word_ci("empty") && self.peek_n_word_ci(1, "file")
                {
                    self.advance();
                    self.advance();
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::CreateEmptyFile { path });
                }
                if word == "create" && self.consume_word_ci("temporary") {
                    if self.consume_word_ci("folder") || self.consume_word_ci("directory") {
                        return Ok(CommandKind::CreateTempFolder);
                    }
                    let _ = self.consume_word_ci("file");
                    return Ok(CommandKind::CreateTempFile);
                }
                if self.consume_word_ci("file") {
                    let path = self.parse_arg_expr()?;
                    return Ok(CommandKind::CreateFile { path });
                }
                if word == "create" && self.consume_word_ci("table") {
                    let table = self.parse_arg_expr()?;
                    self.expect_word_ci("in")?;
                    let _ = self.consume_word_ci("database");
                    let db_path = self.parse_arg_expr()?;
                    let _ = self.consume_word_ci("with");
                    let _ = self.consume_word_ci("columns");
                    let mut columns = Vec::new();
                    if matches!(self.peek().kind, TokenKind::LBracket) {
                        if let Expr::List(items) = self.parse_expr()? {
                            for item in items {
                                if let Some(s) = crate::grammar::ast::expr_literal_string(&item) {
                                    columns.push(s);
                                }
                            }
                        }
                    } else {
                        let mut cur_parts = Vec::new();
                        while !self.is_command_boundary() {
                            if matches!(self.peek().kind, TokenKind::Comma) {
                                self.advance();
                                if !cur_parts.is_empty() {
                                    columns.push(cur_parts.join(" "));
                                    cur_parts.clear();
                                }
                                continue;
                            }
                            let tok_str = match &self.peek().kind {
                                TokenKind::DoubleString(s) | TokenKind::SingleString(s) | TokenKind::Word(s) => {
                                    let v = s.clone();
                                    self.advance();
                                    v
                                }
                                _ => break,
                            };
                            cur_parts.push(tok_str);
                        }
                        if !cur_parts.is_empty() {
                            columns.push(cur_parts.join(" "));
                        }
                    }
                    return Ok(CommandKind::DbCreateTable {
                        table,
                        db_path,
                        columns,
                    });
                }
                if word == "create" && self.consume_word_ci("branch") {
                    let name = self.parse_arg_expr()?;
                    return Ok(CommandKind::GitCreateBranch { name });
                }
                if word == "make" {
                    if let Ok(path) = self.parse_arg_expr() {
                        if self.consume_word_ci("executable") {
                            return Ok(CommandKind::MakeExecutable { path });
                        }
                    }
                }
                // `make` with Makefile target -> run external `/usr/bin/make`!
                if self.consume_word_ci("command") {
                    let name = self.parse_arg_expr()?;
                    return Ok(CommandKind::FindCommand { name });
                }
                self.pos = saved;
                self.parse_external_fallback()
            }

            // `link "<src>" to "<dest>"`
            "link" => {
                self.advance();
                self.skip_fillers();
                let src = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let dest = self.parse_arg_expr()?;
                Ok(CommandKind::LinkPath { src, dest })
            }

            // `add "<dir>" to [user] path`
            "add" => {
                self.advance();
                self.skip_fillers();
                let dir = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let _ = self.consume_word_ci("user");
                self.expect_word_ci("path")?;
                Ok(CommandKind::AddToUserPath { dir })
            }

            // `log event "<msg>" [with level "info|warn|error"]`
            "log" if self.peek_n_word_ci(1, "event") => {
                self.advance();
                self.advance();
                let message = self.parse_expr()?;
                let mut level = None;
                if self.consume_word_ci("with") {
                    let _ = self.consume_word_ci("level");
                    level = Some(self.parse_arg_expr()?);
                }
                Ok(CommandKind::LogEvent { message, level })
            }

            // `save note "<text>" [tagged "<tag>"]` | `save secret "<key>" as "<val>"` | `save as spreadsheet "<p>"` | `save as json lines "<p>"` | `save all changes with message "<m>"`
            "save" => {
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("note") {
                    let text = self.parse_expr()?;
                    let tag = if !self.is_command_boundary() && self.consume_word_ci("tagged") {
                        Some(self.parse_arg_expr()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::SaveNote { text, tag });
                }
                if self.consume_word_ci("secret") {
                    let key = self.parse_arg_expr()?;
                    if !self.consume_word_ci("as") && !self.consume_word_ci("to") {
                        bail!("Expected 'as' or 'to' after secret name in 'save secret'");
                    }
                    let value = self.parse_expr()?;
                    return Ok(CommandKind::SaveSecret { key, value });
                }
                if self.consume_word_ci("as") {
                    self.skip_fillers();
                    if self.consume_word_ci("spreadsheet") || self.consume_word_ci("csv") {
                        let path = self.parse_arg_expr()?;
                        return Ok(CommandKind::SaveSpreadsheet { path });
                    }
                    if self.peek_word_ci("json") && self.peek_n_word_ci(1, "lines") {
                        self.advance();
                        self.advance();
                        let path = self.parse_arg_expr()?;
                        return Ok(CommandKind::SaveJsonLines { path });
                    }
                    bail!("Expected 'spreadsheet' or 'json lines' after 'save as'");
                }
                if self.consume_word_ci("all") {
                    let _ = self.consume_word_ci("changes");
                    let _ = self.consume_word_ci("with");
                    let _ = self.consume_word_ci("message");
                    let message = self.parse_expr()?;
                    return Ok(CommandKind::GitSaveAll { message });
                }
                bail!("Expected 'secret', 'as spreadsheet', 'as json lines', or 'all changes' after 'save'")
            }

            // `trash "<path>"` | `empty trash`
            "trash" => {
                self.advance();
                self.skip_fillers();
                let path = self.parse_arg_expr()?;
                Ok(CommandKind::TrashPath { path })
            }
            "empty" if self.peek_n_word_ci(1, "trash") || self.peek_n_word_ci(1, "recycle") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("bin");
                Ok(CommandKind::EmptyTrash)
            }

            // `preview "<file>" [with native]`
            "preview" => {
                self.advance();
                self.skip_fillers();
                let path = self.parse_arg_expr()?;
                let mut native = false;
                if self.consume_word_ci("with") && self.consume_word_ci("native") {
                    native = true;
                } else if self.consume_word_ci("native") {
                    native = true;
                }
                Ok(CommandKind::PreviewFile { path, native })
            }

            // `remove [snapshot | file | directory | package | module] <target>`
            "remove" | "delete" => {
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("snapshot") {
                    let name = self.parse_arg_expr()?;
                    return Ok(CommandKind::DeleteSnapshot { name });
                }
                if self.peek_word_ci("config") && self.peek_n_word_ci(1, "key") {
                    self.advance();
                    self.advance();
                    let key = self.parse_expr()?;
                    // Note: delete config key runs through statement/command path cleanly
                    return Ok(CommandKind::External {
                        program: Expr::RawString("__hsb_delete_config_key__".to_string()),
                        args: vec![key],
                        shell_string: false,
                    });
                }
                if self.consume_word_ci("secret") {
                    let key = self.parse_arg_expr()?;
                    return Ok(CommandKind::DeleteSecret { key });
                }
                if self.peek_word_ci("duplicate") && self.peek_n_word_ci(1, "lines") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::UniqueLines);
                }
                if word == "delete" && self.consume_word_ci("rows") {
                    let _ = self.consume_word_ci("from");
                    let _ = self.consume_word_ci("database");
                    let db_path = self.parse_arg_expr()?;
                    let _ = self.consume_word_ci("table");
                    let table = self.parse_arg_expr()?;
                    let filter = if self.consume_word_ci("where") {
                        Some(self.parse_where_clause_parts()?)
                    } else {
                        None
                    };
                    return Ok(CommandKind::DbDeleteRows {
                        db_path,
                        table,
                        filter,
                    });
                }
                if self.consume_word_ci("package") {
                    let target = self.parse_arg_expr()?;
                    return Ok(CommandKind::PackageOp {
                        action: PackageAction::Remove,
                        target,
                    });
                }
                if self.consume_word_ci("module") {
                    let target = self.parse_arg_expr()?;
                    return Ok(CommandKind::ModuleOp {
                        action: ModuleAction::Remove,
                        target,
                    });
                }
                if self.consume_word_ci("container") {
                    let name = self.parse_arg_expr()?;
                    let force = self.consume_word_ci("force") || self.consume_word_ci("forcefully");
                    return Ok(CommandKind::DockerRemoveContainer { name, force });
                }
                if self.consume_word_ci("image") {
                    let image = self.parse_arg_expr()?;
                    return Ok(CommandKind::DockerRemoveImage { image });
                }
                let mut recursive = false;
                if self.consume_word_ci("directory") || self.consume_word_ci("folder") {
                    recursive = true;
                } else {
                    let _ = self.consume_word_ci("file");
                }
                let path = self.parse_arg_expr()?;
                if word == "remove" && self.consume_word_ci("from") {
                    let _ = self.consume_word_ci("user");
                    self.expect_word_ci("path")?;
                    return Ok(CommandKind::RemoveFromUserPath { dir: path });
                }
                if self.consume_word_ci("recursively") {
                    recursive = true;
                }
                Ok(CommandKind::RemovePath { path, recursive })
            }

            // `copy "a" to "b"` | `copy <expr> to clipboard` | `copy to clipboard`
            "copy" => {
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("to") {
                    self.skip_fillers();
                    self.expect_word_ci("clipboard")?;
                    return Ok(CommandKind::CopyToClipboard { value: None });
                }
                let _ = self.consume_word_ci("file");
                let src = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                self.skip_fillers();
                if self.consume_word_ci("clipboard") {
                    return Ok(CommandKind::CopyToClipboard { value: Some(src) });
                }
                let dst = self.parse_arg_expr()?;
                Ok(CommandKind::CopyPath { src, dst })
            }

            // `paste [from clipboard]`
            "paste" => {
                self.advance();
                if self.consume_word_ci("from") {
                    self.skip_fillers();
                    self.expect_word_ci("clipboard")?;
                }
                Ok(CommandKind::PasteClipboard)
            }

            // `schedule "<script.hsb>" every <N> <unit> | at "<HH:MM>" [as "<name>"]`
            "schedule" => {
                self.advance();
                self.skip_fillers();
                let script = self.parse_arg_expr()?;
                let mut every = None;
                let mut at_time = None;
                if self.consume_word_ci("every") {
                    let amount = self.parse_expr()?;
                    let unit = self.expect_ident()?;
                    every = Some((amount, unit));
                } else if self.consume_word_ci("at") {
                    at_time = Some(self.parse_arg_expr()?);
                } else {
                    bail!("Expected 'every <interval>' or 'at \"<HH:MM>\"' in schedule command");
                }
                let mut name = None;
                if !self.is_command_boundary() && self.consume_word_ci("as") {
                    name = Some(self.parse_arg_expr()?);
                }
                Ok(CommandKind::ScheduleTask {
                    script,
                    every,
                    at_time,
                    name,
                })
            }

            // `unschedule "<name>"`
            "unschedule" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("task");
                let name = self.parse_arg_expr()?;
                Ok(CommandKind::UnscheduleTask { name })
            }

            // `fetch json from "<url>"` | `fetch "<remote>" from [remote] server "<host>" to "<local>"`
            "fetch" if self.peek_n_word_ci(1, "json") => {
                self.advance();
                self.advance();
                self.expect_word_ci("from")?;
                let url = self.parse_arg_expr()?;
                Ok(CommandKind::FetchJson { url })
            }
            "fetch" => {
                self.advance();
                let remote_path = self.parse_arg_expr()?;
                self.expect_word_ci("from")?;
                let _ = self.consume_word_ci("remote");
                self.expect_word_ci("server")?;
                let host = self.parse_arg_expr()?;
                let mut port = None;
                let mut key = None;
                loop {
                    if self.consume_word_ci("port") {
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("using") {
                        let _ = self.consume_word_ci("key");
                        key = Some(self.parse_arg_expr()?);
                    } else {
                        break;
                    }
                }
                self.expect_word_ci("to")?;
                let local = self.parse_arg_expr()?;
                Ok(CommandKind::RemoteFetch {
                    remote_path,
                    host,
                    local,
                    port,
                    key,
                })
            }

            // `download "<url>" to "<path>"` | `download latest changes`
            "download" => {
                self.advance();
                self.skip_fillers();
                if self.peek_word_ci("latest") && self.peek_n_word_ci(1, "changes") {
                    self.advance();
                    self.advance();
                    return Ok(CommandKind::GitDownload);
                }
                let url = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let dest = self.parse_arg_expr()?;
                Ok(CommandKind::DownloadFile { url, dest })
            }

            // `upload changes`
            "upload" if self.peek_n_word_ci(1, "changes") => {
                self.advance();
                self.advance();
                Ok(CommandKind::GitUpload)
            }

            // `compress "<src>" to "<dest.zip|tar.gz>"`
            "compress" => {
                self.advance();
                self.skip_fillers();
                let src = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let dest = self.parse_arg_expr()?;
                Ok(CommandKind::CompressArchive { src, dest })
            }

            // `extract pattern "<pat>" [as "<field>"] [from "<file>"]`
            // `extract "<archive>" to "<dest>"`
            "extract" => {
                self.advance();
                self.skip_fillers();
                if self.consume_word_ci("pattern") {
                    let pattern = self.parse_expr()?;
                    let field = if !self.is_command_boundary() && self.consume_word_ci("as") {
                        Some(self.parse_arg_expr()?)
                    } else {
                        None
                    };
                    let mut source = None;
                    if !self.is_command_boundary()
                        && (self.peek_word_ci("from") || self.peek_word_ci("in"))
                        && !self.is_in_background_clause()
                    {
                        self.advance();
                        self.skip_fillers();
                        let _ = self.consume_word_ci("file");
                        source = Some(self.parse_arg_expr()?);
                    }
                    return Ok(CommandKind::ExtractPattern {
                        pattern,
                        field,
                        source,
                    });
                }
                let archive = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let dest = self.parse_arg_expr()?;
                Ok(CommandKind::ExtractArchive { archive, dest })
            }

            // `notify "<title>" with "<message>"`
            "notify" => {
                self.advance();
                self.skip_fillers();
                let title = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("with");
                let message = if self.is_command_boundary() {
                    Expr::RawString(String::new())
                } else {
                    self.parse_arg_expr()?
                };
                Ok(CommandKind::Notify { title, message })
            }

            // `spotlight [search] "<query>" [in "<dir>"]`
            "spotlight" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("search");
                let _ = self.consume_word_ci("for");
                let query = self.parse_arg_expr()?;
                let mut directory = None;
                if !self.is_command_boundary()
                    && (self.peek_word_ci("in") || self.peek_word_ci("inside"))
                    && !self.is_in_background_clause()
                {
                    self.advance();
                    self.skip_fillers();
                    directory = Some(self.parse_arg_expr()?);
                }
                Ok(CommandKind::SpotlightSearch { query, directory })
            }

            // `open cheatsheet` | `open file explorer` (`open files`) | `open mission control` (`open hub` / `open control`)
            "open" if self.peek_n_word_ci(1, "cheatsheet") => {
                self.advance();
                self.advance();
                Ok(CommandKind::OpenCheatsheet)
            }
            "open" if self.peek_n_word_ci(1, "files")
                || (self.peek_n_word_ci(1, "file") && self.peek_n_word_ci(2, "explorer")) =>
            {
                self.advance();
                if self.consume_word_ci("file") {
                    let _ = self.consume_word_ci("explorer");
                } else {
                    self.advance();
                }
                Ok(CommandKind::OpenFileExplorer)
            }
            "open" if self.peek_n_word_ci(1, "hub")
                || self.peek_n_word_ci(1, "control")
                || (self.peek_n_word_ci(1, "mission") && self.peek_n_word_ci(2, "control")) =>
            {
                self.advance();
                if self.consume_word_ci("mission") {
                    let _ = self.consume_word_ci("control");
                } else {
                    self.advance();
                }
                Ok(CommandKind::OpenMissionControl)
            }
            // `open project ["<name_or_path>"]` | `open app "<name>"` | `open url "<url>"` (falls back to `open` binary/shim otherwise)
            "open" if self.peek_n_word_ci(1, "project") => {
                self.advance();
                self.advance();
                let target = if self.is_command_boundary() {
                    None
                } else {
                    Some(self.parse_arg_expr()?)
                };
                Ok(CommandKind::OpenProject { target })
            }
            "open" if self.peek_n_word_ci(1, "app") || self.peek_n_word_ci(1, "url") => {
                self.advance();
                if self.consume_word_ci("app") {
                    let name = self.parse_arg_expr()?;
                    Ok(CommandKind::OpenApp { name })
                } else {
                    self.advance();
                    let url = self.parse_arg_expr()?;
                    Ok(CommandKind::OpenUrl { url })
                }
            }

            // `keep lines matching pattern "<pat>"`
            "keep" if self.peek_n_word_ci(1, "lines") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("matching");
                let _ = self.consume_word_ci("pattern");
                let pattern = self.parse_expr()?;
                Ok(CommandKind::KeepLinesMatchingPattern { pattern })
            }
            // `keep awake for <N> [seconds|milliseconds|minutes]` | `keep awake while [running] "<cmd>"`
            "keep" if self.peek_n_word_ci(1, "awake") => {
                self.advance();
                self.advance();
                if self.consume_word_ci("while") {
                    let _ = self.consume_word_ci("running");
                    let command = self.parse_arg_expr()?;
                    Ok(CommandKind::KeepAwakeWhile { command })
                } else {
                    let _ = self.consume_word_ci("for");
                    let duration = self.parse_expr()?;
                    let unit = if !self.is_command_boundary() {
                        self.expect_ident()?
                    } else {
                        "seconds".to_string()
                    };
                    Ok(CommandKind::KeepAwakeFor { duration, unit })
                }
            }

            // `move "a" to "b"`
            "move" | "rename" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("file");
                let src = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let dst = self.parse_arg_expr()?;
                Ok(CommandKind::MovePath { src, dst })
            }

            // `wait until url "<url>" responds [with status <N>] [timeout <N> seconds]` | `wait 2 seconds`
            "wait" => {
                self.advance();
                if self.consume_word_ci("until") {
                    let _ = self.consume_word_ci("url");
                    let url = self.parse_arg_expr()?;
                    let _ = self.consume_word_ci("responds");
                    let mut expected_status = None;
                    let mut timeout_secs = None;
                    loop {
                        if self.is_command_boundary() {
                            break;
                        }
                        if self.consume_word_ci("with") {
                            let _ = self.consume_word_ci("status");
                            expected_status = Some(self.parse_expr()?);
                        } else if self.consume_word_ci("status") {
                            expected_status = Some(self.parse_expr()?);
                        } else if self.consume_word_ci("timeout") {
                            timeout_secs = Some(self.parse_expr()?);
                            let _ = self.consume_word_ci("seconds");
                            let _ = self.consume_word_ci("second");
                        } else {
                            break;
                        }
                    }
                    return Ok(CommandKind::WaitUntilUrl {
                        url,
                        expected_status,
                        timeout_secs,
                    });
                }
                let _ = self.consume_word_ci("for");
                let duration = self.parse_expr()?;
                let mut milliseconds = false;
                if self.consume_word_ci("milliseconds")
                    || self.consume_word_ci("millisecond")
                    || self.consume_word_ci("ms")
                {
                    milliseconds = true;
                } else {
                    let _ = self.consume_word_ci("seconds");
                    let _ = self.consume_word_ci("second");
                    let _ = self.consume_word_ci("s");
                }
                Ok(CommandKind::Wait {
                    duration,
                    milliseconds,
                })
            }

            // Job control:
            // `jobs`
            // `foreground [job <N>]` / `bring job <N> to foreground` / `fg [<N>]`
            // `background [job <N>]` / `resume job <N> in background` / `bg [<N>]`
            // `kill job <N>` / `stop job <N>`
            "jobs" => {
                self.advance();
                Ok(CommandKind::Jobs)
            }
            "foreground" | "fg" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("job");
                let job_id = if self.is_command_boundary() {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                Ok(CommandKind::Foreground { job_id })
            }
            "bring" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("job");
                let job_id = Some(self.parse_expr()?);
                let _ = self.consume_word_ci("to");
                self.skip_fillers();
                self.expect_word_ci("foreground")?;
                Ok(CommandKind::Foreground { job_id })
            }
            "background" | "bg" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("job");
                let job_id = if self.is_command_boundary() {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                Ok(CommandKind::Background { job_id })
            }
            "resume" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("job");
                let job_id = if self.is_command_boundary() || self.is_in_background_clause() {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                if self.consume_word_ci("in") {
                    self.skip_fillers();
                    if self.consume_word_ci("foreground") {
                        return Ok(CommandKind::Foreground { job_id });
                    }
                    let _ = self.consume_word_ci("background");
                }
                Ok(CommandKind::Background { job_id })
            }
            "kill" | "terminate" if self.peek_n_word_ci(1, "job") => {
                self.advance();
                self.advance();
                let job_id = self.parse_expr()?;
                Ok(CommandKind::KillJob { job_id })
            }

            // OS Package & Service abstractions:
            // `install package "htop"` | `install module "<pkg>"`
            "install" if self.peek_n_word_ci(1, "package") => {
                self.advance();
                self.advance();
                let target = self.parse_arg_expr()?;
                Ok(CommandKind::PackageOp {
                    action: PackageAction::Install,
                    target,
                })
            }
            "install" if self.peek_n_word_ci(1, "module") => {
                self.advance();
                self.advance();
                let target = self.parse_arg_expr()?;
                Ok(CommandKind::ModuleOp {
                    action: ModuleAction::Install,
                    target,
                })
            }
            "install" => {
                self.advance();
                let image = self.parse_arg_expr()?;
                self.expect_word_ci("with")?;
                let _ = self.consume_word_ci("docker");
                let _ = self.consume_word_ci("and");
                let _ = self.consume_word_ci("launch");
                let mut port = None;
                let mut name = None;
                loop {
                    if self.is_command_boundary() {
                        break;
                    }
                    if self.consume_word_ci("on") {
                        let _ = self.consume_word_ci("port");
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("port") {
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("named") {
                        name = Some(self.parse_arg_expr()?);
                    } else {
                        break;
                    }
                }
                let detached = if self.is_in_background_clause() {
                    self.advance();
                    self.skip_fillers();
                    self.expect_word_ci("background")?;
                    true
                } else {
                    false
                };
                Ok(CommandKind::DockerInstallAndLaunch {
                    image,
                    port,
                    name,
                    detached,
                })
            }
            // `search notes for "<query>"` | `search packages for "<pkg>"`
            "search" if self.peek_n_word_ci(1, "notes") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("for");
                let query = self.parse_arg_expr()?;
                Ok(CommandKind::SearchNotes { query })
            }
            "search" if self.peek_n_word_ci(1, "packages") || self.peek_n_word_ci(1, "package") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("for");
                let target = self.parse_arg_expr()?;
                Ok(CommandKind::PackageOp {
                    action: PackageAction::Search,
                    target,
                })
            }
            "check"
                if self.peek_n_word_ci(1, "status")
                    || self.peek_n_word_ci(1, "service") =>
            {
                self.advance();
                let _ = self.consume_word_ci("status");
                let _ = self.consume_word_ci("of");
                self.skip_fillers();
                self.expect_word_ci("service")?;
                let service = self.parse_arg_expr()?;
                Ok(CommandKind::ServiceOp {
                    action: ServiceAction::Status,
                    service,
                })
            }
            "check" if self.peek_n_word_ci(1, "connection") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("to");
                let host = self.parse_arg_expr()?;
                let count = if self.consume_word_ci("count") {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::CheckConnection { host, count })
            }
            // `start project [on port <N>]`
            "start" if self.peek_n_word_ci(1, "project") => {
                self.advance();
                self.advance();
                let mut port = None;
                if self.consume_word_ci("on") {
                    let _ = self.consume_word_ci("port");
                    port = Some(self.parse_expr()?);
                } else if self.consume_word_ci("port") {
                    port = Some(self.parse_expr()?);
                }
                Ok(CommandKind::StartProject { port })
            }
            "start" if self.peek_n_word_ci(1, "container") => {
                self.advance();
                self.advance();
                let name = self.parse_arg_expr()?;
                Ok(CommandKind::StartContainer { name })
            }
            "start" if self.peek_n_word_ci(1, "stack") => {
                self.advance();
                self.advance();
                let file = if !self.is_command_boundary() && self.consume_word_ci("from") {
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::ComposeStart { file })
            }
            "stop" if self.peek_n_word_ci(1, "container") => {
                self.advance();
                self.advance();
                let name = self.parse_arg_expr()?;
                Ok(CommandKind::StopContainer { name })
            }
            "stop" if self.peek_n_word_ci(1, "stack") => {
                self.advance();
                self.advance();
                let file = if !self.is_command_boundary() && self.consume_word_ci("from") {
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::ComposeStop { file })
            }
            "restart" if self.peek_n_word_ci(1, "container") => {
                self.advance();
                self.advance();
                let name = self.parse_arg_expr()?;
                Ok(CommandKind::DockerRestartContainer { name })
            }
            "restart" if self.peek_n_word_ci(1, "stack") => {
                self.advance();
                self.advance();
                let file = if !self.is_command_boundary() && self.consume_word_ci("from") {
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::ComposeRestart { file })
            }
            // `compare files "<p1>" and "<p2>"`
            "compare" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("files");
                let left = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("and");
                let _ = self.consume_word_ci("with");
                let right = self.parse_arg_expr()?;
                Ok(CommandKind::CompareFiles { left, right })
            }
            // `reverse lines`
            "reverse" => {
                self.advance();
                let _ = self.consume_word_ci("lines");
                Ok(CommandKind::ReverseLines)
            }
            // `number lines`
            "number" => {
                self.advance();
                let _ = self.consume_word_ci("lines");
                Ok(CommandKind::NumberLines)
            }
            // `convert media "<src>" to "<dest>"` | `convert to uppercase` | `convert <N> <from_unit> to <to_unit>`
            "convert" => {
                self.advance();
                if self.consume_word_ci("media") {
                    let src = self.parse_arg_expr()?;
                    self.expect_word_ci("to")?;
                    let dest = self.parse_arg_expr()?;
                    return Ok(CommandKind::ConvertMedia { src, dest });
                }
                if self.consume_word_ci("to") {
                    let uppercase =
                        if self.consume_word_ci("uppercase") || self.consume_word_ci("upper") {
                            true
                        } else {
                            let _ = self.consume_word_ci("lowercase");
                            let _ = self.consume_word_ci("lower");
                            false
                        };
                    return Ok(CommandKind::ConvertCase { uppercase });
                }
                let amount = self.parse_expr()?;
                let from_unit = self.expect_ident()?;
                self.expect_word_ci("to")?;
                let to_unit = self.expect_ident()?;
                Ok(CommandKind::ConvertUnits {
                    amount,
                    from_unit,
                    to_unit,
                })
            }
            // `split by "<delim>" taking column <N>`
            "split" => {
                self.advance();
                let _ = self.consume_word_ci("by");
                let delimiter = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("taking");
                let _ = self.consume_word_ci("column");
                let _ = self.consume_word_ci("field");
                let column = self.parse_expr()?;
                Ok(CommandKind::SplitColumn { delimiter, column })
            }
            // `join lines with "<sep>"`
            "join" => {
                self.advance();
                let _ = self.consume_word_ci("lines");
                let _ = self.consume_word_ci("with");
                let separator = self.parse_arg_expr()?;
                Ok(CommandKind::JoinLines { separator })
            }
            // `trace route to "<host>"`
            "trace" if self.peek_n_word_ci(1, "route") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("to");
                let host = self.parse_arg_expr()?;
                Ok(CommandKind::TraceRoute { host })
            }
            // `lookup domain "<domain>"`
            "lookup" => {
                self.advance();
                let _ = self.consume_word_ci("domain");
                let domain = self.parse_arg_expr()?;
                Ok(CommandKind::LookupDomain { domain })
            }
            // `test port <N> on "<host>"`
            "test" if self.peek_n_word_ci(1, "port") => {
                self.advance();
                self.advance();
                let port = self.parse_expr()?;
                self.expect_word_ci("on")?;
                let host = self.parse_arg_expr()?;
                Ok(CommandKind::TestPort { port, host })
            }
            // `how do i "<query>"`
            "how" if self.peek_n_word_ci(1, "do") && self.peek_n_word_ci(2, "i") => {
                self.advance();
                self.advance();
                self.advance();
                let query = self.parse_arg_expr()?;
                Ok(CommandKind::HowDoI { query })
            }
            // `group by <field>`
            "group" if self.peek_n_word_ci(1, "by") => {
                self.advance();
                self.advance();
                let field = self.expect_ident()?;
                Ok(CommandKind::GroupByField { field })
            }
            // `calculate <sum|average|minimum|maximum|count> of <field> [grouped by <field>]`
            "calculate" => {
                self.advance();
                let func_word = self.expect_ident()?.to_ascii_lowercase();
                let func = match func_word.as_str() {
                    "sum" | "total" => AggFunc::Sum,
                    "average" | "avg" | "mean" => AggFunc::Average,
                    "minimum" | "min" => AggFunc::Minimum,
                    "maximum" | "max" => AggFunc::Maximum,
                    "count" => AggFunc::Count,
                    _ => bail!("Unknown aggregation '{}': expected sum, average, minimum, maximum, or count", func_word),
                };
                self.expect_word_ci("of")?;
                let field = self.expect_ident()?;
                let mut group_by = None;
                if self.consume_word_ci("grouped") {
                    self.expect_word_ci("by")?;
                    group_by = Some(self.expect_ident()?);
                }
                Ok(CommandKind::CalculateAgg {
                    func,
                    field,
                    group_by,
                })
            }
            // `insert row <map> into database "<db>" table "<table>"`
            "insert" if self.peek_n_word_ci(1, "row") => {
                self.advance();
                self.advance();
                let row = self.parse_expr()?;
                self.expect_word_ci("into")?;
                let _ = self.consume_word_ci("database");
                let db_path = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("table");
                let table = self.parse_arg_expr()?;
                Ok(CommandKind::DbInsertRow {
                    row,
                    db_path,
                    table,
                })
            }
            // `update rows in database "<db>" table "<table>" setting <col> to <val> [where ...]`
            "update" if self.peek_n_word_ci(1, "rows") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("in");
                let _ = self.consume_word_ci("database");
                let db_path = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("table");
                let table = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("setting");
                let column = self.expect_ident()?;
                self.expect_word_ci("to")?;
                let value = self.parse_expr()?;
                let filter = if self.consume_word_ci("where") {
                    Some(self.parse_where_clause_parts()?)
                } else {
                    None
                };
                Ok(CommandKind::DbUpdateRows {
                    db_path,
                    table,
                    column,
                    value,
                    filter,
                })
            }
            // `switch to branch "<name>"` | `switch cluster context to "<ctx>"`
            "switch" if self.peek_n_word_ci(1, "cluster") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("context");
                let _ = self.consume_word_ci("to");
                let context = self.parse_arg_expr()?;
                Ok(CommandKind::K8sSwitchContext { context })
            }
            "switch" => {
                self.advance();
                let _ = self.consume_word_ci("to");
                self.expect_word_ci("branch")?;
                let name = self.parse_arg_expr()?;
                Ok(CommandKind::GitSwitchBranch { name })
            }
            // `on remote server "<host>" [port <N>] [using key "<k>"] run "<cmd>"`
            // `on all servers in <list> [port <N>] [using key "<k>"] run "<cmd>"`
            "on" if self.peek_n_word_ci(1, "remote") || self.peek_n_word_ci(1, "all") => {
                self.advance();
                let is_fleet = self.consume_word_ci("all");
                if is_fleet {
                    let _ = self.consume_word_ci("servers");
                    self.expect_word_ci("in")?;
                    let hosts = self.parse_expr()?;
                    let mut port = None;
                    let mut key = None;
                    loop {
                        if self.consume_word_ci("port") {
                            port = Some(self.parse_expr()?);
                        } else if self.consume_word_ci("using") {
                            let _ = self.consume_word_ci("key");
                            key = Some(self.parse_arg_expr()?);
                        } else {
                            break;
                        }
                    }
                    self.expect_word_ci("run")?;
                    let command = self.parse_arg_expr()?;
                    Ok(CommandKind::RemoteFleetRun {
                        hosts,
                        port,
                        key,
                        command,
                    })
                } else {
                    self.expect_word_ci("remote")?;
                    self.expect_word_ci("server")?;
                    let host = self.parse_arg_expr()?;
                    let mut port = None;
                    let mut key = None;
                    loop {
                        if self.consume_word_ci("port") {
                            port = Some(self.parse_expr()?);
                        } else if self.consume_word_ci("using") {
                            let _ = self.consume_word_ci("key");
                            key = Some(self.parse_arg_expr()?);
                        } else {
                            break;
                        }
                    }
                    self.expect_word_ci("run")?;
                    let command = self.parse_arg_expr()?;
                    Ok(CommandKind::RemoteRun {
                        host,
                        port,
                        key,
                        command,
                    })
                }
            }
            // `send "<local>" to remote server "<host>" [port <N>] [using key "<k>"] at "<remote>"`
            "send" => {
                self.advance();
                let local = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let _ = self.consume_word_ci("remote");
                self.expect_word_ci("server")?;
                let host = self.parse_arg_expr()?;
                let mut port = None;
                let mut key = None;
                loop {
                    if self.consume_word_ci("port") {
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("using") {
                        let _ = self.consume_word_ci("key");
                        key = Some(self.parse_arg_expr()?);
                    } else {
                        break;
                    }
                }
                self.expect_word_ci("at")?;
                let remote_path = self.parse_arg_expr()?;
                Ok(CommandKind::RemoteSend {
                    local,
                    host,
                    remote_path,
                    port,
                    key,
                })
            }
            // `watch and test [in "<dir>"]`
            "watch" if self.peek_n_word_ci(1, "and") && self.peek_n_word_ci(2, "test") => {
                self.advance();
                self.advance();
                self.advance();
                let mut directory = None;
                if !self.is_command_boundary()
                    && (self.peek_word_ci("in") || self.peek_word_ci("inside"))
                    && !self.is_in_background_clause()
                {
                    self.advance();
                    self.skip_fillers();
                    directory = Some(self.parse_arg_expr()?);
                }
                Ok(CommandKind::WatchAndTest { directory })
            }
            // `watch folder "<dir>" [matching "<glob>"] and whenever files change run "<cmd>"`
            "watch" if self.peek_n_word_ci(1, "folder") || self.peek_n_word_ci(1, "directory") => {
                self.advance();
                self.advance();
                let dir = self.parse_arg_expr()?;
                let mut pattern = None;
                if self.consume_word_ci("matching") {
                    pattern = Some(self.parse_arg_expr()?);
                }
                let _ = self.consume_word_ci("and");
                let _ = self.consume_word_ci("whenever");
                let _ = self.consume_word_ci("files");
                let _ = self.consume_word_ci("change");
                self.expect_word_ci("run")?;
                let command = self.parse_arg_expr()?;
                Ok(CommandKind::WatchFolder {
                    dir,
                    pattern,
                    command,
                })
            }
            // `hash file "<path>" [with sha256]` | `hash text "<str>" [with sha256]`
            "hash" => {
                self.advance();
                let is_file = if self.consume_word_ci("file") {
                    true
                } else {
                    let _ = self.consume_word_ci("text");
                    false
                };
                let target = self.parse_arg_expr()?;
                if self.consume_word_ci("with") {
                    let _ = self.consume_word_ci("sha256");
                }
                if is_file {
                    Ok(CommandKind::HashFile { path: target })
                } else {
                    Ok(CommandKind::HashText { text: target })
                }
            }
            // `generate gitignore for "<stack>"` | `generate readme for "<name>"` | `generate uuid` | `generate secret [length <N>]`
            "generate" if self.peek_n_word_ci(1, "gitignore") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("for");
                let stack = self.parse_arg_expr()?;
                Ok(CommandKind::GenerateGitignore { stack })
            }
            "generate" if self.peek_n_word_ci(1, "readme") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("for");
                let project_name = self.parse_arg_expr()?;
                Ok(CommandKind::GenerateReadme { project_name })
            }
            "generate" if self.peek_n_word_ci(1, "uuid") => {
                self.advance();
                self.advance();
                Ok(CommandKind::GenerateUuid)
            }
            "generate" if self.peek_n_word_ci(1, "stack") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("file");
                let _ = self.consume_word_ci("for");
                let services = if matches!(self.peek().kind, TokenKind::LBracket) {
                    self.parse_expr()?
                } else {
                    let mut items = Vec::new();
                    while !self.is_command_boundary() && !self.peek_word_ci("saving") {
                        items.push(self.parse_arg_expr()?);
                        if matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                        }
                    }
                    Expr::List(items)
                };
                let output_file = if !self.is_command_boundary() && self.consume_word_ci("saving") {
                    let _ = self.consume_word_ci("to");
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::ComposeGenerate {
                    services,
                    output_file,
                })
            }
            "generate" if self.peek_n_word_ci(1, "github") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("workflow");
                let _ = self.consume_word_ci("for");
                let stack = self.parse_arg_expr()?;
                Ok(CommandKind::GenerateGithubWorkflow { stack })
            }
            "generate" if self.peek_n_word_ci(1, "qr") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("code");
                let _ = self.consume_word_ci("for");
                let text = self.parse_arg_expr()?;
                let save_path = if !self.is_command_boundary() && self.consume_word_ci("saving") {
                    let _ = self.consume_word_ci("to");
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::GenerateQrCode { text, save_path })
            }
            "generate" if self.peek_n_word_ci(1, "secret") => {
                self.advance();
                self.advance();
                let length = if self.consume_word_ci("length") {
                    Some(self.parse_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::GenerateSecret { length })
            }
            // `stop process on port <N>`
            "stop" if self.peek_n_word_ci(1, "process") => {
                self.advance(); // stop
                self.advance(); // process
                self.expect_word_ci("on")?;
                self.expect_word_ci("port")?;
                let port = self.parse_expr()?;
                Ok(CommandKind::StopProcessOnPort { port })
            }
            "start" | "stop" | "restart" if self.peek_n_word_ci(1, "service") => {
                let action = match word.as_str() {
                    "start" => ServiceAction::Start,
                    "stop" => ServiceAction::Stop,
                    _ => ServiceAction::Restart,
                };
                self.advance();
                self.advance();
                let service = self.parse_arg_expr()?;
                Ok(CommandKind::ServiceOp { action, service })
            }

            // Explicit function invocation: `call greet with "Alice", "Hello"`
            "call" => {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("function");
                let name = self.expect_ident()?;
                let mut args = Vec::new();
                if self.consume_word_ci("with") {
                    while !self.is_command_boundary() {
                        args.push(self.parse_expr()?);
                        if matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                } else {
                    while !self.is_command_boundary() {
                        args.push(self.parse_arg_expr()?);
                    }
                }
                Ok(CommandKind::CallFunction { name, args })
            }

            // v5 Builders & Power-User Verbs:
            "clean" if self.peek_n_word_ci(1, "project") => {
                self.advance();
                self.advance();
                Ok(CommandKind::CleanProject)
            }
            "serve" if self.peek_n_word_ci(1, "folder") || self.peek_n_word_ci(1, "directory") => {
                self.advance();
                self.advance();
                let dir = self.parse_arg_expr()?;
                let mut port = None;
                if self.consume_word_ci("on") {
                    let _ = self.consume_word_ci("port");
                    port = Some(self.parse_expr()?);
                } else if self.consume_word_ci("port") {
                    port = Some(self.parse_expr()?);
                }
                Ok(CommandKind::ServeFolder { dir, port })
            }
            "snapshot" if self.peek_n_word_ci(1, "folder") || self.peek_n_word_ci(1, "directory") => {
                self.advance();
                self.advance();
                let dir = self.parse_arg_expr()?;
                self.expect_word_ci("as")?;
                let name = self.parse_arg_expr()?;
                Ok(CommandKind::SnapshotFolder { dir, name })
            }
            "restore" if self.peek_n_word_ci(1, "snapshot") => {
                self.advance();
                self.advance();
                let name = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let target_dir = self.parse_arg_expr()?;
                Ok(CommandKind::RestoreSnapshot { name, target_dir })
            }
            "repair" if self.peek_n_word_ci(1, "system") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("setup");
                Ok(CommandKind::RunDoctor { fix: true })
            }
            "fix" if self.peek_n_word_ci(1, "last") && self.peek_n_word_ci(2, "error") => {
                self.advance();
                self.advance();
                self.advance();
                Ok(CommandKind::FixLastError)
            }
            "monitor" => {
                self.advance();
                let pipeline_cmd = self.parse_arg_expr()?;
                let mut interval_secs = None;
                if self.consume_word_ci("every") {
                    interval_secs = Some(self.parse_expr()?);
                    let _ = self.consume_word_ci("seconds");
                    let _ = self.consume_word_ci("second");
                }
                Ok(CommandKind::MonitorPipeline {
                    pipeline_cmd,
                    interval_secs,
                })
            }
            "benchmark" => {
                self.advance();
                let command = self.parse_arg_expr()?;
                let repeat = if self.consume_word_ci("repeat") {
                    let r = self.parse_expr()?;
                    let _ = self.consume_word_ci("times");
                    Some(r)
                } else {
                    None
                };
                Ok(CommandKind::Benchmark { command, repeat })
            }
            "load" if self.peek_n_word_ci(1, "test") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("url");
                let url = self.parse_arg_expr()?;
                let mut requests = None;
                let mut concurrency = None;
                loop {
                    if self.consume_word_ci("requests") {
                        requests = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("concurrency") {
                        concurrency = Some(self.parse_expr()?);
                    } else {
                        break;
                    }
                }
                Ok(CommandKind::LoadTestUrl {
                    url,
                    requests,
                    concurrency,
                })
            }
            "encode" => {
                self.advance();
                let text = self.parse_expr()?;
                let _ = self.consume_word_ci("as");
                let format = self.expect_ident()?;
                Ok(CommandKind::EncodeText { text, format })
            }
            "decode" => {
                self.advance();
                let text = self.parse_expr()?;
                let _ = self.consume_word_ci("from");
                let format = self.expect_ident()?;
                Ok(CommandKind::DecodeText { text, format })
            }
            "sleep" if self.peek_n_word_ci(1, "for") => {
                self.advance();
                self.advance();
                let amount = self.parse_expr()?;
                let unit = if !self.is_command_boundary() {
                    self.expect_ident()?
                } else {
                    "seconds".to_string()
                };
                Ok(CommandKind::SleepFor { amount, unit })
            }
            "wake" if self.peek_n_word_ci(1, "device") => {
                self.advance();
                self.advance();
                let mac = self.parse_arg_expr()?;
                Ok(CommandKind::WakeDevice { mac })
            }
            "bookmark" => {
                self.advance();
                let _ = self.consume_word_ci("folder");
                let dir = self.parse_arg_expr()?;
                self.expect_word_ci("as")?;
                let alias = self.parse_arg_expr()?;
                Ok(CommandKind::BookmarkFolder { dir, alias })
            }
            "jump" if self.peek_n_word_ci(1, "to") => {
                self.advance();
                self.advance();
                let alias = self.parse_arg_expr()?;
                Ok(CommandKind::JumpToBookmark { alias })
            }

            // v6 Docker, Kubernetes & Omni-Terminal Verbs:
            "containerize" => {
                self.advance();
                let _ = self.consume_word_ci("project");
                let mut port = None;
                let mut tag = None;
                loop {
                    if self.is_command_boundary() {
                        break;
                    }
                    if self.consume_word_ci("on") {
                        let _ = self.consume_word_ci("port");
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("port") {
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("named") {
                        tag = Some(self.parse_arg_expr()?);
                    } else {
                        break;
                    }
                }
                Ok(CommandKind::ContainerizeProject { port, tag })
            }
            "build" if self.peek_n_word_ci(1, "image") => {
                self.advance();
                self.advance();
                let tag = self.parse_arg_expr()?;
                let dir = if !self.is_command_boundary() && self.consume_word_ci("from") {
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::DockerBuildImage { tag, dir })
            }
            "pull" if self.peek_n_word_ci(1, "image") => {
                self.advance();
                self.advance();
                let image = self.parse_arg_expr()?;
                Ok(CommandKind::DockerPullImage { image })
            }
            "push" if self.peek_n_word_ci(1, "image") => {
                self.advance();
                self.advance();
                let image = self.parse_arg_expr()?;
                Ok(CommandKind::DockerPushImage { image })
            }
            "prune" if self.peek_n_word_ci(1, "unused") || self.peek_n_word_ci(1, "containers") => {
                self.advance();
                let _ = self.consume_word_ci("unused");
                let _ = self.consume_word_ci("containers");
                let _ = self.consume_word_ci("and");
                let _ = self.consume_word_ci("images");
                Ok(CommandKind::DockerPrune)
            }
            "scale" if self.peek_n_word_ci(1, "service") => {
                self.advance();
                self.advance();
                let service = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let replicas = self.parse_expr()?;
                let _ = self.consume_word_ci("instances");
                Ok(CommandKind::ComposeScale { service, replicas })
            }
            "scale" if self.peek_n_word_ci(1, "deployment") => {
                self.advance();
                self.advance();
                let name = self.parse_arg_expr()?;
                self.expect_word_ci("to")?;
                let replicas = self.parse_expr()?;
                let _ = self.consume_word_ci("replicas");
                let namespace = if !self.is_command_boundary() && self.consume_word_ci("in") {
                    let _ = self.consume_word_ci("namespace");
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::K8sScaleDeployment {
                    name,
                    replicas,
                    namespace,
                })
            }
            "deploy" if self.peek_n_word_ci(1, "manifest") => {
                self.advance();
                self.advance();
                let file = self.parse_arg_expr()?;
                let namespace = if !self.is_command_boundary() && self.consume_word_ci("in") {
                    let _ = self.consume_word_ci("namespace");
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::K8sDeployManifest { file, namespace })
            }
            "deploy" if self.peek_n_word_ci(1, "project") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("to");
                let _ = self.consume_word_ci("server");
                let server = self.parse_arg_expr()?;
                let mut port = None;
                let mut app_name = None;
                loop {
                    if self.is_command_boundary() {
                        break;
                    }
                    if self.consume_word_ci("on") {
                        let _ = self.consume_word_ci("port");
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("port") {
                        port = Some(self.parse_expr()?);
                    } else if self.consume_word_ci("named") {
                        app_name = Some(self.parse_arg_expr()?);
                    } else {
                        break;
                    }
                }
                Ok(CommandKind::DeployProjectToServer {
                    server,
                    port,
                    app_name,
                })
            }
            "forward" if self.peek_n_word_ci(1, "port") => {
                self.advance();
                self.advance();
                let local_port = self.parse_expr()?;
                self.expect_word_ci("to")?;
                let _ = self.consume_word_ci("pod");
                let pod = self.parse_arg_expr()?;
                let _ = self.consume_word_ci("port");
                let remote_port = self.parse_expr()?;
                let namespace = if !self.is_command_boundary() && self.consume_word_ci("in") {
                    let _ = self.consume_word_ci("namespace");
                    Some(self.parse_arg_expr()?)
                } else {
                    None
                };
                Ok(CommandKind::K8sPortForward {
                    local_port,
                    pod,
                    remote_port,
                    namespace,
                })
            }
            "flush" if self.peek_n_word_ci(1, "dns") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("cache");
                Ok(CommandKind::FlushDnsCache)
            }
            "resolve" if self.peek_n_word_ci(1, "full") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("path");
                let _ = self.consume_word_ci("of");
                let path = self.parse_arg_expr()?;
                Ok(CommandKind::ResolveFullPath { path })
            }
            "take" if self.peek_n_word_ci(1, "screenshot") => {
                self.advance();
                self.advance();
                let _ = self.consume_word_ci("saving");
                let _ = self.consume_word_ci("to");
                let path = self.parse_arg_expr()?;
                Ok(CommandKind::TakeScreenshot { path })
            }
            "lock" if self.peek_n_word_ci(1, "screen") => {
                self.advance();
                self.advance();
                Ok(CommandKind::LockScreen)
            }

            // Explicit external command runner:
            // `run "uname -a"` (shell_string = true if 1 quoted string with spaces and no extra args)
            // OR `run git status` / `run "git" with "status"`
            "run" | "execute" | "running" => {
                self.advance();
                self.skip_fillers();
                if word == "run" && self.consume_word_ci("image") {
                    let image = self.parse_arg_expr()?;
                    let mut port_mapping = None;
                    let mut name = None;
                    let mut volumes = Vec::new();
                    let mut envs = Vec::new();
                    loop {
                        if self.is_command_boundary() {
                            break;
                        }
                        if self.consume_word_ci("on") {
                            let _ = self.consume_word_ci("port");
                            port_mapping = Some(self.parse_arg_expr()?);
                        } else if self.consume_word_ci("port") {
                            port_mapping = Some(self.parse_arg_expr()?);
                        } else if self.consume_word_ci("named") {
                            name = Some(self.parse_arg_expr()?);
                        } else if self.consume_word_ci("with") {
                            if self.consume_word_ci("volume") {
                                volumes.push(self.parse_arg_expr()?);
                            } else if self.consume_word_ci("env") {
                                envs.push(self.parse_arg_expr()?);
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    let detached = if self.is_in_background_clause() {
                        self.advance();
                        self.skip_fillers();
                        self.expect_word_ci("background")?;
                        true
                    } else {
                        false
                    };
                    return Ok(CommandKind::DockerRunImage {
                        image,
                        port_mapping,
                        name,
                        volumes,
                        envs,
                        detached,
                    });
                }
                if word == "execute" {
                    let saved_exec = self.pos;
                    if let Ok(cmd_expr) = self.parse_arg_expr() {
                        if self.consume_word_ci("inside") {
                            let _ = self.consume_word_ci("container");
                            let container = self.parse_arg_expr()?;
                            return Ok(CommandKind::DockerExec {
                                command: cmd_expr,
                                container,
                            });
                        }
                    }
                    self.pos = saved_exec;
                }
                if self.peek_word_ci("system") && self.peek_n_word_ci(1, "doctor") {
                    self.advance();
                    self.advance();
                    let fix = self.consume_word_ci("fix");
                    return Ok(CommandKind::RunDoctor { fix });
                }
                if self.consume_word_ci("powershell") {
                    let command = self.parse_arg_expr()?;
                    return Ok(CommandKind::RunPowerShell { command });
                }
                if self.consume_word_ci("wasm") {
                    let path = self.parse_arg_expr()?;
                    let mut args = Vec::new();
                    if self.consume_word_ci("with") {
                        while !self.is_command_boundary() {
                            args.push(self.parse_arg_expr()?);
                            if matches!(self.peek().kind, TokenKind::Comma) {
                                self.advance();
                            }
                        }
                    } else {
                        args = self.parse_remaining_raw_args()?;
                    }
                    return Ok(CommandKind::RunWasm { path, args });
                }
                let _ = self.consume_word_ci("command");
                let program = self.parse_arg_expr()?;
                let mut args = Vec::new();
                if self.consume_word_ci("with") {
                    let _ = self.consume_word_ci("arguments");
                    while !self.is_command_boundary() {
                        args.push(self.parse_arg_expr()?);
                        if matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                        }
                    }
                } else {
                    args = self.parse_remaining_raw_args()?;
                }
                let shell_string = args.is_empty()
                    && matches!(
                        &program,
                        Expr::InterpolatedString(s) | Expr::RawString(s) if s.contains(' ')
                    );
                Ok(CommandKind::External {
                    program,
                    args,
                    shell_string,
                })
            }

            // Bare command fallback (`nvim Cargo.toml`, `htop`, `git status`, or user function `greet "World"`)
            _ => self.parse_external_fallback(),
        }
    }

    fn is_in_background_fallback_check(&self) -> bool {
        if self.peek_word_ci("background") {
            return true;
        }
        self.peek_word_ci("the") && self.peek_n_word_ci(1, "background")
    }

    fn parse_list_files_tail(&mut self) -> Result<CommandKind> {
        let mut directory = None;
        let mut glob_pattern = None;
        loop {
            if self.is_command_boundary() {
                break;
            }
            if (self.peek_word_ci("in") || self.peek_word_ci("inside"))
                && !self.is_in_background_clause()
            {
                self.advance();
                self.skip_fillers();
                let _ = self.consume_word_ci("directory");
                let _ = self.consume_word_ci("folder");
                directory = Some(self.parse_arg_expr()?);
            } else if self.consume_word_ci("matching") {
                self.skip_fillers();
                let _ = self.consume_word_ci("pattern");
                glob_pattern = Some(self.parse_arg_expr()?);
            } else if directory.is_none() {
                directory = Some(self.parse_arg_expr()?);
            } else {
                break;
            }
        }
        Ok(CommandKind::ListFiles {
            directory,
            glob_pattern,
        })
    }

    fn parse_external_fallback(&mut self) -> Result<CommandKind> {
        let program = self.parse_arg_expr()?;
        let args = self.parse_remaining_raw_args()?;
        Ok(CommandKind::External {
            program,
            args,
            shell_string: false,
        })
    }

    fn parse_remaining_raw_args(&mut self) -> Result<Vec<Expr>> {
        let mut args = Vec::new();
        while !self.is_command_boundary() {
            args.push(self.parse_arg_expr()?);
        }
        Ok(args)
    }

    /// Parses a single command-line argument (string, number, list, variable `{x}`, or bare path/flag/word).
    fn parse_arg_expr(&mut self) -> Result<Expr> {
        let t = self.peek().clone();
        match t.kind {
            TokenKind::DoubleString(s) => {
                self.advance();
                Ok(Expr::InterpolatedString(s))
            }
            TokenKind::SingleString(s) => {
                self.advance();
                Ok(Expr::RawString(s))
            }
            TokenKind::Int(n) => {
                self.advance();
                Ok(Expr::Int(n))
            }
            TokenKind::Float(f) => {
                self.advance();
                Ok(Expr::Float(f))
            }
            TokenKind::Word(w) => {
                self.advance();
                Ok(Expr::BareWord(w))
            }
            TokenKind::Minus => {
                self.advance();
                Ok(Expr::BareWord("-".to_string()))
            }
            TokenKind::Slash => {
                self.advance();
                Ok(Expr::BareWord("/".to_string()))
            }
            TokenKind::Star => {
                self.advance();
                Ok(Expr::BareWord("*".to_string()))
            }
            _ => self.parse_expr(),
        }
    }

    // -------------------------------------------------------------------------
    // Expressions (`Expr`)
    // -------------------------------------------------------------------------

    pub fn parse_expr(&mut self) -> Result<Expr> {
        self.parse_additive_expr()
    }

    fn parse_additive_expr(&mut self) -> Result<Expr> {
        let mut left = self.parse_multiplicative_expr()?;
        loop {
            let op = if matches!(self.peek().kind, TokenKind::Plus) || self.peek_word_ci("plus") {
                Some(BinaryOp::Add)
            } else if matches!(self.peek().kind, TokenKind::Minus) || self.peek_word_ci("minus") {
                Some(BinaryOp::Sub)
            } else {
                None
            };
            if let Some(op) = op {
                self.advance();
                let right = self.parse_multiplicative_expr()?;
                left = Expr::Binary {
                    left: Box::new(left),
                    op,
                    right: Box::new(right),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_multiplicative_expr(&mut self) -> Result<Expr> {
        let mut left = self.parse_postfix_expr()?;
        loop {
            if matches!(self.peek().kind, TokenKind::Star)
                || (self.peek_word_ci("multiplied") && self.peek_n_word_ci(1, "by"))
            {
                if self.peek_word_ci("multiplied") {
                    self.advance();
                    self.advance();
                } else {
                    self.advance();
                }
                let right = self.parse_postfix_expr()?;
                left = Expr::Binary {
                    left: Box::new(left),
                    op: BinaryOp::Mul,
                    right: Box::new(right),
                };
            } else if matches!(self.peek().kind, TokenKind::Slash)
                || (self.peek_word_ci("divided") && self.peek_n_word_ci(1, "by"))
            {
                if self.peek_word_ci("divided") {
                    self.advance();
                    self.advance();
                } else {
                    self.advance();
                }
                let right = self.parse_postfix_expr()?;
                left = Expr::Binary {
                    left: Box::new(left),
                    op: BinaryOp::Div,
                    right: Box::new(right),
                };
            } else if matches!(self.peek().kind, TokenKind::Percent)
                || self.peek_word_ci("modulo")
            {
                self.advance();
                let right = self.parse_postfix_expr()?;
                left = Expr::Binary {
                    left: Box::new(left),
                    op: BinaryOp::Mod,
                    right: Box::new(right),
                };
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_postfix_expr(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary_expr()?;
        while matches!(self.peek().kind, TokenKind::LBracket) {
            self.advance();
            let idx = self.parse_expr()?;
            if !matches!(self.peek().kind, TokenKind::RBracket) {
                bail!("Expected ']' after index expression");
            }
            self.advance();
            expr = Expr::Index {
                target: Box::new(expr),
                index: Box::new(idx),
            };
        }
        Ok(expr)
    }

    fn parse_primary_expr(&mut self) -> Result<Expr> {
        self.skip_fillers();
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::DoubleString(s) => {
                self.advance();
                Ok(Expr::InterpolatedString(s))
            }
            TokenKind::SingleString(s) => {
                self.advance();
                Ok(Expr::RawString(s))
            }
            TokenKind::Int(n) => {
                self.advance();
                Ok(Expr::Int(n))
            }
            TokenKind::Float(f) => {
                self.advance();
                Ok(Expr::Float(f))
            }
            TokenKind::LParen => {
                self.advance();
                let inner = self.parse_expr()?;
                if !matches!(self.peek().kind, TokenKind::RParen) {
                    bail!("Expected ')' at line {}, col {}", tok.line, tok.col);
                }
                self.advance();
                Ok(inner)
            }
            TokenKind::LBracket => {
                // Array / List literal: `["a", "b", "c"]`
                self.advance();
                let mut items = Vec::new();
                self.skip_newlines();
                while !matches!(self.peek().kind, TokenKind::RBracket | TokenKind::Eof) {
                    items.push(self.parse_expr()?);
                    self.skip_newlines();
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                if !matches!(self.peek().kind, TokenKind::RBracket) {
                    bail!("Expected ']' to close list literal");
                }
                self.advance();
                Ok(Expr::List(items))
            }
            TokenKind::LBrace => {
                // Map literal: `{"host": "localhost", "port": 8080}`
                self.advance();
                let mut entries = Vec::new();
                self.skip_newlines();
                while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                    let key = match &self.peek().kind {
                        TokenKind::Word(w) => {
                            let k = w.clone();
                            self.advance();
                            Expr::RawString(k)
                        }
                        _ => self.parse_expr()?,
                    };
                    if !matches!(self.peek().kind, TokenKind::Colon) && !self.consume_word_ci("to")
                    {
                        bail!("Expected ':' in map literal");
                    } else if matches!(self.peek().kind, TokenKind::Colon) {
                        self.advance();
                    }
                    let val = self.parse_expr()?;
                    entries.push((key, val));
                    self.skip_newlines();
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.advance();
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
                if !matches!(self.peek().kind, TokenKind::RBrace) {
                    bail!("Expected '}}' to close map literal");
                }
                self.advance();
                Ok(Expr::Map(entries))
            }
            TokenKind::Word(ref w) => {
                let lower = w.to_ascii_lowercase();
                match lower.as_str() {
                    "true" | "yes" => {
                        self.advance();
                        Ok(Expr::Bool(true))
                    }
                    "false" | "no" => {
                        self.advance();
                        Ok(Expr::Bool(false))
                    }
                    "null" | "nothing" | "none" => {
                        self.advance();
                        Ok(Expr::Null)
                    }
                    // `list of "a", "b", "c"`
                    "list" if self.peek_n_word_ci(1, "of") => {
                        self.advance();
                        self.advance();
                        let mut items = vec![self.parse_expr()?];
                        while matches!(self.peek().kind, TokenKind::Comma) {
                            self.advance();
                            items.push(self.parse_expr()?);
                        }
                        Ok(Expr::List(items))
                    }
                    // `empty list` / `empty map`
                    "empty" if self.peek_n_word_ci(1, "list") => {
                        self.advance();
                        self.advance();
                        Ok(Expr::List(Vec::new()))
                    }
                    "empty" if self.peek_n_word_ci(1, "map") => {
                        self.advance();
                        self.advance();
                        Ok(Expr::Map(Vec::new()))
                    }
                    // `length of <expr>`
                    "length" if self.peek_n_word_ci(1, "of") => {
                        self.advance();
                        self.advance();
                        let target = self.parse_postfix_expr()?;
                        Ok(Expr::LengthOf(Box::new(target)))
                    }
                    // `item <idx> of <target>` / `key <k> of <target>` / `get <k> from <target>`
                    "item" | "key" | "get" => {
                        let saved = self.pos;
                        self.advance();
                        if let Ok(idx) = self.parse_expr() {
                            if self.consume_word_ci("of")
                                || self.consume_word_ci("in")
                                || self.consume_word_ci("from")
                            {
                                let target = self.parse_postfix_expr()?;
                                return Ok(Expr::Index {
                                    target: Box::new(target),
                                    index: Box::new(idx),
                                });
                            }
                        }
                        self.pos = saved;
                        self.advance();
                        Ok(Expr::Var(w.clone()))
                    }
                    // `files matching "**/*.rs" [in "src"]`
                    "files" if self.peek_n_word_ci(1, "matching") => {
                        self.advance();
                        self.advance();
                        let pattern = self.parse_expr()?;
                        let mut base_dir = None;
                        if self.peek_word_ci("in") && !self.is_in_background_clause() {
                            self.advance();
                            base_dir = Some(Box::new(self.parse_expr()?));
                        }
                        Ok(Expr::GlobFiles {
                            pattern: Box::new(pattern),
                            base_dir,
                        })
                    }
                    // Command substitution: `output of running "..."` or `output of <pipeline>`
                    "output" if self.peek_n_word_ci(1, "of") => {
                        self.advance(); // output
                        self.advance(); // of
                        self.skip_fillers();
                        let prev = self.stop_on_comparison;
                        self.stop_on_comparison = true;
                        let pipe = self.parse_pipeline();
                        self.stop_on_comparison = prev;
                        Ok(Expr::CommandOutput(Box::new(pipe?)))
                    }
                    // `read config key "<path>"` in expression position
                    "read" if self.peek_n_word_ci(1, "config") && self.peek_n_word_ci(2, "key") => {
                        self.advance();
                        self.advance();
                        self.advance();
                        let key = self.parse_expr()?;
                        Ok(Expr::ReadConfigKey(Box::new(key)))
                    }
                    // `read secret "<key>"` in expression position
                    "read" if self.peek_n_word_ci(1, "secret") => {
                        self.advance();
                        self.advance();
                        let key = self.parse_expr()?;
                        Ok(Expr::ReadSecret(Box::new(key)))
                    }
                    // `query json|yaml|toml|data "<path>" in "<file>"` in expression position
                    "query"
                        if self.peek_n_word_ci(1, "json")
                            || self.peek_n_word_ci(1, "yaml")
                            || self.peek_n_word_ci(1, "toml")
                            || self.peek_n_word_ci(1, "data") =>
                    {
                        self.advance();
                        self.advance();
                        let query = self.parse_expr()?;
                        self.expect_word_ci("in")?;
                        let path = self.parse_arg_expr()?;
                        Ok(Expr::QueryStructured {
                            query: Box::new(query),
                            path: Box::new(path),
                        })
                    }
                    // `paste from clipboard` in expression position
                    "paste" if self.peek_n_word_ci(1, "from") && self.peek_n_word_ci(2, "clipboard") => {
                        self.advance();
                        self.advance();
                        self.advance();
                        Ok(Expr::PasteClipboard)
                    }
                    // `fetch json from "<url>"` in expression position
                    "fetch" if self.peek_n_word_ci(1, "json") && self.peek_n_word_ci(2, "from") => {
                        self.advance();
                        self.advance();
                        self.advance();
                        let url = self.parse_expr()?;
                        Ok(Expr::FetchJson(Box::new(url)))
                    }
                    // `hash file "<path>" [with sha256]` / `hash text "<str>" [with sha256]` in expression position
                    "hash" if self.peek_n_word_ci(1, "file") || self.peek_n_word_ci(1, "text") => {
                        self.advance();
                        let is_file = if self.consume_word_ci("file") {
                            true
                        } else {
                            self.advance();
                            false
                        };
                        let arg = self.parse_arg_expr()?;
                        if self.consume_word_ci("with") {
                            let _ = self.consume_word_ci("sha256");
                        }
                        if is_file {
                            Ok(Expr::HashFile(Box::new(arg)))
                        } else {
                            Ok(Expr::HashText(Box::new(arg)))
                        }
                    }
                    // `generate secret [length <N>]` in expression position
                    "generate" if self.peek_n_word_ci(1, "secret") => {
                        self.advance();
                        self.advance();
                        let len = if self.consume_word_ci("length") {
                            Some(Box::new(self.parse_expr()?))
                        } else {
                            None
                        };
                        Ok(Expr::GenerateSecret(len))
                    }
                    // `last exit code`
                    "last"
                        if self.peek_n_word_ci(1, "exit")
                            && self.peek_n_word_ci(2, "code") =>
                    {
                        self.advance();
                        self.advance();
                        self.advance();
                        Ok(Expr::LastExitCode)
                    }
                    _ => {
                        self.advance();
                        // If the word contains glob/path/brace characters (`/`, `*`, `{`, `.`), treat as BareWord
                        if w.contains('/')
                            || w.contains('*')
                            || w.contains('{')
                            || w.starts_with('.')
                            || w.starts_with('~')
                        {
                            Ok(Expr::BareWord(w.clone()))
                        } else {
                            Ok(Expr::Var(w.clone()))
                        }
                    }
                }
            }
            _ => Err(anyhow!(
                "Expected expression at line {}, col {}, found {:?}",
                tok.line,
                tok.col,
                tok.kind
            )),
        }
    }
}
