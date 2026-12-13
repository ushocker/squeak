//! Compiles decrypted specs into [`DeviceProfile`]s.
//!
//! Specs are programs, but report layouts are declarative. We keep the layouts
//! (`struct`, `derived-struct`), evaluate the few simple expressions inside
//! them, and skip everything else. Only commands that send their layout as one
//! plain HID report are kept, which leaves out firmware updates by design.

mod eval;
mod reader;

use std::collections::BTreeMap;

use crate::extract::SpecSources;
use crate::layout::{Command, DeviceProfile, Field, Kind, Rule};
use eval::Env;
use reader::Expr;

#[derive(Debug, thiserror::Error)]
pub enum SpecError {
    #[error("no spec named {0}")]
    NotFound(String),
    #[error("{name}: {reason}")]
    Syntax { name: String, reason: String },
    #[error("{0} includes itself")]
    IncludeLoop(String),
}

/// A report layout before we know how it is sent.
#[derive(Clone)]
struct Struct {
    request: Vec<Field>,
    reply: Vec<Field>,
}

struct Compiler<'a> {
    sources: &'a SpecSources,
    env: Env,
    structs: BTreeMap<String, Struct>,
    /// Report length per command, for commands sent as a single plain report.
    transports: BTreeMap<String, usize>,
    usage_page: Option<u16>,
    usage: Option<u16>,
    including: Vec<String>,
}

/// Compiles every device in the named spec that has usable commands.
pub fn compile(sources: &SpecSources, name: &str) -> Result<Vec<DeviceProfile>, SpecError> {
    let forms = read(sources, name)?;
    let mut profiles = Vec::new();
    for form in &forms {
        let Some(("device", [ids, body @ ..])) = form.call() else { continue };
        let mut compiler = Compiler {
            sources,
            env: Env::default(),
            structs: BTreeMap::new(),
            transports: BTreeMap::new(),
            usage_page: None,
            usage: None,
            including: vec![name.to_owned()],
        };
        // Definitions at the top of the file are shared by its devices.
        for shared in forms.iter().filter(|f| !matches!(f.call(), Some(("device", _)))) {
            compiler.form(shared)?;
        }
        for form in body {
            compiler.form(form)?;
        }
        let ids = match ids.list() {
            Some(list) if ids.call().is_none() => list,
            _ => std::slice::from_ref(ids),
        };
        for id in ids.iter().filter_map(|id| compiler.env.int(id)) {
            profiles.extend(compiler.profile(name, id));
        }
    }
    Ok(profiles)
}

fn read(sources: &SpecSources, name: &str) -> Result<Vec<Expr>, SpecError> {
    let source = sources.get(name).ok_or_else(|| SpecError::NotFound(name.into()))?;
    reader::parse(source).map_err(|reason| SpecError::Syntax { name: name.into(), reason })
}

impl Compiler<'_> {
    fn form(&mut self, form: &Expr) -> Result<(), SpecError> {
        match form.call() {
            Some(("include", [Expr::Text(file)])) => self.include(file)?,
            Some(("includable", forms)) => {
                for form in forms {
                    self.form(form)?;
                }
            }
            Some(("define", [target, body @ ..])) => self.env.define(target, body),
            Some(("usage-page", [n])) => self.usage_page = self.int(n),
            Some(("usage", [n])) => self.usage = self.int(n),
            Some(("struct", [Expr::Symbol(name), parts @ ..])) => {
                // A later definition replaces an earlier one, even if we can't use it.
                match self.structure(parts) {
                    Some(s) => self.structs.insert(name.clone(), s),
                    None => self.structs.remove(name),
                };
            }
            Some(("derived-struct", [Expr::Symbol(name), Expr::Symbol(base), changes @ ..])) => {
                match self.derive(base, changes) {
                    Some(s) => self.structs.insert(name.clone(), s),
                    None => self.structs.remove(name),
                };
            }
            Some(("api", [Expr::Symbol(name), parts @ ..])) => {
                match self.plain_report(parts) {
                    Some(len) => self.transports.insert(name.clone(), len),
                    None => self.transports.remove(name),
                };
            }
            Some(("derived-api", [Expr::Symbol(name), Expr::Symbol(base)])) => {
                if let Some(&len) = self.transports.get(base) {
                    self.transports.insert(name.clone(), len);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn include(&mut self, file: &str) -> Result<(), SpecError> {
        if self.including.iter().any(|f| f == file) {
            return Err(SpecError::IncludeLoop(file.into()));
        }
        self.including.push(file.into());
        for form in read(self.sources, file)? {
            self.form(&form)?;
        }
        self.including.pop();
        Ok(())
    }

    fn int<T: TryFrom<i64>>(&self, expr: &Expr) -> Option<T> {
        self.env.int(expr)?.try_into().ok()
    }

    fn structure(&self, parts: &[Expr]) -> Option<Struct> {
        let section = |wanted: &str| {
            parts.iter().find_map(|p| p.call().filter(|(head, _)| *head == wanted).map(|(_, fields)| fields))
        };
        let (request, reply) = match (section("outgoing"), section("incoming")) {
            (None, None) => (parts, &[][..]),
            (out, inc) => (out.unwrap_or_default(), inc.unwrap_or_default()),
        };
        let packed = parts.iter().any(|p| matches!(p.call(), Some(("unaligned", []))));
        let result = Struct { request: self.fields(request)?, reply: self.fields(reply)? };
        // Without (unaligned), multi-byte fields would need padding we don't model.
        let single_bytes = |f: &Field| matches!(f.kind, Kind::U8 | Kind::Bytes(_));
        (packed || result.request.iter().chain(&result.reply).all(single_bytes)).then_some(result)
    }

    fn fields(&self, parts: &[Expr]) -> Option<Vec<Field>> {
        parts
            .iter()
            .filter_map(|p| p.call().filter(|(head, _)| *head == "field"))
            .map(|(_, args)| self.field(args))
            .collect()
    }

    fn field(&self, args: &[Expr]) -> Option<Field> {
        let [name, kind, options @ ..] = args else { return None };
        let (mut repeat, mut size, mut rule) = (1, None, Rule::Any);
        for option in options {
            match option.call()? {
                ("repeat", [n]) => repeat = self.int(n)?,
                ("size", [n]) => size = Some(self.int(n)?),
                ("constant", [n]) => rule = Rule::Constant(self.int(n)?),
                ("range", [low, high]) => rule = Rule::Range(self.int(low)?, self.int(high)?),
                ("values", list) => rule = Rule::OneOf(list.iter().map(|v| self.int(v)).collect::<Option<_>>()?),
                _ => return None,
            }
        }
        let kind = match kind.symbol()? {
            "uint8" => Kind::U8,
            "uint16" => Kind::U16,
            "uint32" => Kind::U32,
            "bytearray" => Kind::Bytes(size?),
            other => Kind::Struct(self.structs.get(other)?.request.clone()),
        };
        Some(Field { name: name.symbol()?.into(), kind, repeat, rule })
    }

    fn derive(&self, base: &str, changes: &[Expr]) -> Option<Struct> {
        let mut result = self.structs.get(base)?.clone();
        for change in changes {
            let ("constant-replacement", [field, value]) = change.call()? else { return None };
            let field = field.symbol()?;
            let value = self.int(value)?;
            result.request.iter_mut().find(|f| f.name == field)?.rule = Rule::Constant(value);
        }
        Some(result)
    }

    /// Report length, if the command is exactly one `(chunk HIDIO len payload)`.
    fn plain_report(&self, parts: &[Expr]) -> Option<usize> {
        let mut transfers = parts.iter().filter_map(Expr::call).filter(|(h, _)| matches!(*h, "api-write" | "api-read"));
        let (_, [Expr::Symbol(interface), chunk]) = transfers.next()? else { return None };
        if interface != "HID" || transfers.next().is_some() {
            return None;
        }
        match chunk.call()? {
            ("chunk" | "read-chunk", [Expr::Symbol(how), len, Expr::Symbol(what)])
                if how == "HIDIO" && what == "payload" =>
            {
                self.int(len)
            }
            _ => None,
        }
    }

    fn profile(&self, name: &str, id: i64) -> Option<DeviceProfile> {
        let commands: BTreeMap<_, _> = self
            .transports
            .iter()
            .filter_map(|(name, &report_len)| {
                let Struct { request, reply } = self.structs.get(name)?.clone();
                let fits = request.iter().map(Field::size).sum::<usize>() <= report_len;
                (fits && !request.is_empty()).then(|| (name.clone(), Command { report_len, request, reply }))
            })
            .collect();
        let id = u32::try_from(id).ok()?;
        (!commands.is_empty()).then_some(DeviceProfile {
            name: name.into(),
            vendor_id: (id >> 16) as u16,
            product_id: id as u16,
            usage_page: self.usage_page?,
            usage: self.usage?,
            commands,
            dpi_table: self.dpi_table(),
        })
    }

    /// Reads the `(case sensor-value ((raw) dpi) ...)` lookup, if there is one.
    fn dpi_table(&self) -> BTreeMap<u32, u32> {
        let Some(body) = self.env.function_ending_with("cpi-from-sensor-value") else { return BTreeMap::new() };
        let Some(("case", [_, clauses @ ..])) = body.last().and_then(Expr::call) else { return BTreeMap::new() };
        clauses
            .iter()
            .filter_map(|clause| match clause.list()? {
                [Expr::List(raw), dpi] => Some((self.int(dpi)?, self.int(raw.first()?)?)),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An invented device, written to exercise the same constructs real specs use.
    const SHARED: &str = r#"
        (define top 4)
        (includable
          (define (op n) (binary-or (mask) n))
          (define (toy-cpi-from-sensor-value v) (case v ((0x01) 100) ((0x03) 200) (else 0)))
          (struct pixel (field r uint8) (field g uint8))
          (struct glow (unaligned)
            (outgoing (field id uint8 (constant 0)) (field cmd uint8 (constant (op 0x05)))
                      (field level uint8 (range 0 top)) (field ms uint32) (field px pixel (repeat 2)))
            (incoming (field id uint8 (constant 0)) (field cmd uint8 (constant (op 0x05))) (field err uint8)))
          (api glow (mixes-reads-writes) (api-write HID (read-chunk HIDIO 33 payload)))
          (derived-struct glow_raw glow (constant-replacement cmd 0x77))
          (derived-api glow_raw glow)
          (struct fw_update (unaligned) (field name uint8 (repeat 8)))
          (api fw_update (is-firmware-update) (api-write HID (chunk HIDCONFIG 12 [1]) (read-chunk HIDIO 33 payload)))
          (struct padded (field a uint8) (field b uint32))
          (api padded (api-write HID (chunk HIDIO 33 payload))))
    "#;
    const DEVICE: &str = r#"
        (define toy-id 0x12345678)
        (device toy-id (usage-page 0xff00) (usage 1) (define (mask) 0x40) (include "shared"))
        (device 0x12345679 (usage-page 0xff00) (usage 1) (define (mask) 0))
    "#;

    fn sources() -> SpecSources {
        [("shared", SHARED), ("toy", DEVICE), ("loop", "(include \"loop\") (device 1)")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into()
    }

    #[test]
    fn compiles_layouts() {
        let profiles = compile(&sources(), "toy").unwrap();
        assert_eq!(profiles.len(), 1, "the device without commands is skipped");
        let toy = &profiles[0];
        assert_eq!((toy.vendor_id, toy.product_id, toy.usage_page), (0x1234, 0x5678, 0xff00));
        assert_eq!(toy.dpi_table, [(100, 1), (200, 3)].into());
        assert_eq!(toy.commands.keys().collect::<Vec<_>>(), ["glow", "glow_raw"], "no firmware or padded commands");
        let glow = &toy.commands["glow"];
        assert_eq!(glow.report_len, 33);
        assert_eq!(glow.request[1].rule, Rule::Constant(0x45));
        assert_eq!(glow.request[2].rule, Rule::Range(0, 4));
        assert_eq!(glow.request[4].size(), 4);
        assert_eq!(toy.commands["glow_raw"].request[1].rule, Rule::Constant(0x77));
    }

    #[test]
    fn include_loops_and_missing_files_are_errors() {
        assert!(matches!(compile(&sources(), "loop"), Err(SpecError::IncludeLoop(_))));
        assert!(matches!(compile(&sources(), "nope"), Err(SpecError::NotFound(_))));
    }
}
