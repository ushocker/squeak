//! Parser for the Lisp dialect the specs are written in.

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Symbol(String),
    List(Vec<Expr>),
    /// `[...]` byte arrays, `{...}` records and quoted forms. None of these
    /// matter for report layouts, so their contents are dropped.
    Other,
}

impl Expr {
    pub fn symbol(&self) -> Option<&str> {
        if let Expr::Symbol(s) = self { Some(s) } else { None }
    }

    pub fn list(&self) -> Option<&[Expr]> {
        if let Expr::List(l) = self { Some(l) } else { None }
    }

    /// For `(head args...)`, the head symbol and its arguments.
    pub fn call(&self) -> Option<(&str, &[Expr])> {
        let (head, args) = self.list()?.split_first()?;
        Some((head.symbol()?, args))
    }
}

const MAX_DEPTH: usize = 200;

pub fn parse(source: &str) -> Result<Vec<Expr>, String> {
    let mut reader = Reader { rest: source };
    let mut forms = Vec::new();
    while let Some(form) = reader.next(0)? {
        match form {
            Item::Expr(e) => forms.push(e),
            Item::Close(c) => return Err(format!("unexpected '{c}'")),
        }
    }
    Ok(forms)
}

enum Item {
    Expr(Expr),
    Close(char),
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn skip_blank(&mut self) {
        loop {
            self.rest = self.rest.trim_start();
            if !self.rest.starts_with(';') {
                return;
            }
            self.rest = self.rest.split_once('\n').map_or("", |(_, tail)| tail);
        }
    }

    fn next(&mut self, depth: usize) -> Result<Option<Item>, String> {
        if depth > MAX_DEPTH {
            return Err("nested too deeply".into());
        }
        self.skip_blank();
        let Some(c) = self.rest.chars().next() else { return Ok(None) };
        let expr = match c {
            '(' | '[' | '{' => {
                self.rest = &self.rest[1..];
                let items = self.until(
                    match c {
                        '(' => ')',
                        '[' => ']',
                        _ => '}',
                    },
                    depth,
                )?;
                if c == '(' { Expr::List(items) } else { Expr::Other }
            }
            ')' | ']' | '}' => {
                self.rest = &self.rest[1..];
                return Ok(Some(Item::Close(c)));
            }
            '\'' | '`' | ',' => {
                self.rest = self.rest[1..].trim_start_matches('@');
                match self.next(depth + 1)? {
                    Some(Item::Expr(_)) => Expr::Other,
                    _ => return Err("nothing after quote".into()),
                }
            }
            '"' => Expr::Text(self.text()?),
            _ => self.atom(),
        };
        Ok(Some(Item::Expr(expr)))
    }

    fn until(&mut self, close: char, depth: usize) -> Result<Vec<Expr>, String> {
        let mut items = Vec::new();
        loop {
            match self.next(depth + 1)? {
                Some(Item::Expr(e)) => items.push(e),
                Some(Item::Close(c)) if c == close => return Ok(items),
                Some(Item::Close(c)) => return Err(format!("expected '{close}', found '{c}'")),
                None => return Err(format!("missing '{close}'")),
            }
        }
    }

    fn text(&mut self) -> Result<String, String> {
        let mut out = String::new();
        let mut chars = self.rest.char_indices().skip(1);
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.rest = &self.rest[i + 1..];
                    return Ok(out);
                }
                '\\' => out.extend(chars.next().map(|(_, c)| if c == 'n' { '\n' } else { c })),
                _ => out.push(c),
            }
        }
        Err("unterminated string".into())
    }

    fn atom(&mut self) -> Expr {
        let end = self.rest.find(|c: char| c.is_whitespace() || "()[]{}\";".contains(c)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        let hex = word.strip_prefix("0x").and_then(|h| i64::from_str_radix(h, 16).ok());
        match word {
            "#t" => Expr::Bool(true),
            "#f" => Expr::Bool(false),
            _ => hex
                .or_else(|| word.parse().ok())
                .map(Expr::Int)
                .or_else(|| {
                    word.starts_with(|c: char| c.is_ascii_digit() || c == '-')
                        .then(|| word.parse().ok().map(Expr::Float))?
                })
                .unwrap_or_else(|| Expr::Symbol(word.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_dialect() {
        let forms = parse("; note\n(a-b 0x1F -2 1.5 #t \"x\\\"y\" [1 2] {k: 3} '(q)) c").unwrap();
        let expected = Expr::List(vec![
            Expr::Symbol("a-b".into()),
            Expr::Int(31),
            Expr::Int(-2),
            Expr::Float(1.5),
            Expr::Bool(true),
            Expr::Text("x\"y".into()),
            Expr::Other,
            Expr::Other,
            Expr::Other,
        ]);
        assert_eq!(forms, [expected, Expr::Symbol("c".into())]);
    }

    #[test]
    fn reports_unbalanced_input() {
        for bad in ["(", ")", "(]", "\"x", "'", &"(".repeat(5000)] {
            assert!(parse(bad).is_err(), "{bad:.10}");
        }
    }
}
