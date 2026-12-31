use std::mem;

const NESTING: usize = 64;
const REDIRECTIONS: [&str; 12] = [
    "<<<", "<<-", "<<", "<>", "<&", "<", "&>>", "&>", ">>", ">|", ">&", ">",
];

pub struct Word {
    pub text: String,
    pub start: usize,
}

pub fn simple_commands(text: &str) -> Vec<Vec<Word>> {
    let mut parser = Parser {
        text,
        pos: 0,
        nesting: 0,
        heredocs: Vec::new(),
        commands: Vec::new(),
    };
    parser.list(End::Text);
    parser.commands
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Text,
    Paren,
    Backtick,
}

struct Heredoc {
    delimiter: String,
    strip_tabs: bool,
    live: bool,
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    nesting: usize,
    heredocs: Vec<Heredoc>,
    commands: Vec<Vec<Word>>,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn list(&mut self, end: End) {
        let mut command = Vec::new();
        let mut parens = 0usize;
        while let Some(c) = self.peek() {
            if let Some(op) = self.redirection() {
                self.redirect(op, end);
                continue;
            }
            match c {
                ' ' | '\t' => {
                    self.bump();
                }
                '\\' if self.rest().starts_with("\\\n") => self.pos += 2,
                '\n' => {
                    self.bump();
                    self.finish(&mut command);
                    for doc in mem::take(&mut self.heredocs) {
                        self.heredoc(&doc);
                    }
                }
                '#' => {
                    let line = self.rest().find('\n').unwrap_or(self.rest().len());
                    self.pos += line;
                }
                ')' if end == End::Paren && parens == 0 => {
                    self.bump();
                    break;
                }
                '`' if end == End::Backtick => {
                    self.bump();
                    break;
                }
                '(' | ')' => {
                    self.bump();
                    parens = if c == '(' {
                        parens + 1
                    } else {
                        parens.saturating_sub(1)
                    };
                    self.finish(&mut command);
                }
                ';' | '&' | '|' => {
                    self.bump();
                    if self.rest().starts_with([';', '&', '|']) {
                        self.bump();
                    }
                    self.finish(&mut command);
                }
                _ => {
                    let start = self.pos;
                    let (text, _) = self.word(end);
                    command.push(Word { text, start });
                }
            }
        }
        self.finish(&mut command);
    }

    fn finish(&mut self, command: &mut Vec<Word>) {
        if !command.is_empty() {
            self.commands.push(mem::take(command));
        }
    }

    fn redirection(&self) -> Option<&'static str> {
        let rest = self.rest();
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let after = &rest[digits..];
        REDIRECTIONS
            .into_iter()
            .find(|op| after.starts_with(op) && (digits == 0 || !op.starts_with('&')))
    }

    fn redirect(&mut self, op: &str, end: End) {
        let digits = self.rest().bytes().take_while(u8::is_ascii_digit).count();
        self.pos += digits + op.len();
        while self.rest().starts_with([' ', '\t']) {
            self.bump();
        }
        let (target, quoted) = self.word(end);
        if op == "<<" || op == "<<-" {
            self.heredocs.push(Heredoc {
                delimiter: target,
                strip_tabs: op == "<<-",
                live: !quoted,
            });
        }
    }

    fn heredoc(&mut self, doc: &Heredoc) {
        while self.pos < self.text.len() {
            let line_end = self
                .rest()
                .find('\n')
                .map_or(self.text.len(), |at| self.pos + at);
            let line = &self.text[self.pos..line_end];
            let line = if doc.strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if line == doc.delimiter {
                self.pos = (line_end + 1).min(self.text.len());
                return;
            }
            if !doc.live {
                self.pos = (line_end + 1).min(self.text.len());
                continue;
            }
            while let Some(c) = self.peek() {
                match c {
                    '\n' => {
                        self.bump();
                        break;
                    }
                    '\\' => {
                        self.bump();
                        self.bump();
                    }
                    '$' if self.rest().starts_with("$((") => {
                        self.pos += 2;
                        self.arithmetic();
                    }
                    '$' if self.rest().starts_with("$(") => {
                        self.pos += 2;
                        self.nested(End::Paren);
                    }
                    '`' => {
                        self.bump();
                        self.nested(End::Backtick);
                    }
                    _ => {
                        self.bump();
                    }
                }
            }
        }
    }

    fn word(&mut self, end: End) -> (String, bool) {
        let mut text = String::new();
        let mut quoted = false;
        while let Some(c) = self.peek() {
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => break,
                '`' if end == End::Backtick => break,
                '\\' => {
                    quoted = true;
                    self.bump();
                    match self.bump() {
                        Some('\n') | None => {}
                        Some(c) => text.push(c),
                    }
                }
                '\'' => {
                    quoted = true;
                    self.bump();
                    self.single(&mut text);
                }
                '"' => {
                    quoted = true;
                    self.bump();
                    self.double(&mut text);
                }
                '$' => quoted |= self.dollar(&mut text, false),
                '`' => self.backtick(&mut text),
                c => {
                    self.bump();
                    text.push(c);
                }
            }
        }
        (text, quoted)
    }

    fn single(&mut self, text: &mut String) {
        while let Some(c) = self.bump() {
            if c == '\'' {
                return;
            }
            text.push(c);
        }
    }

    fn ansi(&mut self, text: &mut String) {
        while let Some(c) = self.bump() {
            match c {
                '\'' => return,
                '\\' => match self.bump() {
                    Some(c @ ('\'' | '\\')) => text.push(c),
                    Some(c) => {
                        text.push('\\');
                        text.push(c);
                    }
                    None => text.push('\\'),
                },
                c => text.push(c),
            }
        }
    }

    fn double(&mut self, text: &mut String) {
        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    self.bump();
                    return;
                }
                '\\' => {
                    self.bump();
                    match self.peek() {
                        Some('\n') => {
                            self.bump();
                        }
                        Some(c @ ('$' | '`' | '"' | '\\')) => {
                            self.bump();
                            text.push(c);
                        }
                        _ => text.push('\\'),
                    }
                }
                '$' => {
                    self.dollar(text, true);
                }
                '`' => self.backtick(text),
                c => {
                    self.bump();
                    text.push(c);
                }
            }
        }
    }

    fn dollar(&mut self, text: &mut String, in_double: bool) -> bool {
        let start = self.pos;
        self.bump();
        match self.peek() {
            Some('\'') if !in_double => {
                self.bump();
                self.ansi(text);
                return true;
            }
            Some('"') if !in_double => {
                self.bump();
                self.double(text);
                return true;
            }
            Some('(') => {
                self.bump();
                if self.peek() == Some('(') {
                    self.arithmetic();
                } else {
                    self.nested(End::Paren);
                }
            }
            Some('{') => self.braces(),
            _ => {}
        }
        text.push_str(&self.text[start..self.pos]);
        false
    }

    fn backtick(&mut self, text: &mut String) {
        let start = self.pos;
        self.bump();
        self.nested(End::Backtick);
        text.push_str(&self.text[start..self.pos]);
    }

    fn nested(&mut self, end: End) {
        if self.nesting < NESTING {
            self.nesting += 1;
            self.list(end);
            self.nesting -= 1;
        }
    }

    fn arithmetic(&mut self) {
        let mut depth = 1usize;
        while let Some(c) = self.bump() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn braces(&mut self) {
        let mut depth = 0usize;
        while let Some(c) = self.bump() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }
}
