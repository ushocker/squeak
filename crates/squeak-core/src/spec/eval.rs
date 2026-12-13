//! Evaluates the small integer expressions found inside report layouts.

use std::collections::HashMap;

use super::reader::Expr;

const MAX_DEPTH: usize = 64;

#[derive(Clone)]
struct Definition {
    params: Vec<String>,
    body: Vec<Expr>,
}

/// Definitions seen so far. Later ones replace earlier ones, as in the specs.
#[derive(Default)]
pub struct Env {
    definitions: HashMap<String, Definition>,
}

impl Env {
    /// Records `(define name value)` or `(define (name params...) body...)`.
    pub fn define(&mut self, target: &Expr, body: &[Expr]) {
        let (name, params) = match target {
            Expr::Symbol(name) => (name.as_str(), &[][..]),
            _ => match target.call() {
                Some(call) => call,
                None => return,
            },
        };
        let params = params.iter().filter_map(Expr::symbol).map(str::to_owned).collect();
        self.definitions.insert(name.to_owned(), Definition { params, body: body.to_vec() });
    }

    pub fn function_ending_with(&self, suffix: &str) -> Option<&[Expr]> {
        self.definitions.iter().find(|(name, _)| name.ends_with(suffix)).map(|(_, d)| &d.body[..])
    }

    /// The value of an integer expression, or `None` if it isn't one we support.
    pub fn int(&self, expr: &Expr) -> Option<i64> {
        self.eval(expr, &HashMap::new(), 0)
    }

    fn eval(&self, expr: &Expr, locals: &HashMap<&str, i64>, depth: usize) -> Option<i64> {
        if depth > MAX_DEPTH {
            return None;
        }
        match expr {
            Expr::Int(n) => Some(*n),
            Expr::Symbol(name) => locals.get(name.as_str()).copied().or_else(|| self.apply(name, &[], depth)),
            Expr::List(_) => {
                let (name, args) = expr.call()?;
                let args: Vec<i64> = args.iter().map(|a| self.eval(a, locals, depth + 1)).collect::<Option<_>>()?;
                let fold = |f: fn(i64, i64) -> Option<i64>| args.iter().copied().map(Some).reduce(|a, b| f(a?, b?))?;
                match name {
                    "binary-or" => fold(|a, b| Some(a | b)),
                    "binary-and" => fold(|a, b| Some(a & b)),
                    "+" => fold(i64::checked_add),
                    "-" => fold(i64::checked_sub),
                    "*" => fold(i64::checked_mul),
                    _ => self.apply(name, &args, depth),
                }
            }
            _ => None,
        }
    }

    fn apply(&self, name: &str, args: &[i64], depth: usize) -> Option<i64> {
        let definition = self.definitions.get(name)?;
        let [body] = &definition.body[..] else { return None };
        if definition.params.len() != args.len() {
            return None;
        }
        let locals = definition.params.iter().map(String::as_str).zip(args.iter().copied()).collect();
        self.eval(body, &locals, depth + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::reader::parse;
    use super::*;

    #[test]
    fn evaluates_calls_and_overrides() {
        let mut env = Env::default();
        for form in
            parse("(define m 1) (define (op n) (binary-or m n)) (define m 0x40) (define (spin) (spin))").unwrap()
        {
            let (_, args) = form.call().unwrap();
            env.define(&args[0], &args[1..]);
        }
        let int = |s: &str| env.int(&parse(s).unwrap()[0]);
        assert_eq!(int("(op 0x2A)"), Some(0x6a));
        assert_eq!(int("(- 10 (* 2 3))"), Some(4));
        assert_eq!(int("(spin)"), None);
        assert_eq!(int("(op)"), None);
        assert_eq!(int("\"text\""), None);
    }
}
