//! A proved module as a C library other languages load
//! (`accord build --target c`), with its C header and its Python and Rust
//! bindings. **Experimental:** the interface can change.
//!
//! Each `pub fn` is a C function that checks what the proofs assume of its
//! caller, since a host is outside them: each pointer, each number's range,
//! each tag, each text's encoding, each list's length, then every `requires`.
//! Only then does it call the compiled function, whose own runtime checks all
//! stay on. It returns a status ([`accord_runtime::cabi`]) and never ends the
//! host's process.
//!
//! Every number, `Bool`, enum and tag comes in as an `int64_t`, so that a
//! host's conversion to a narrower type can't truncate it unseen. A `Text` or
//! a list comes in as a pointer and a length, and a record or an enum with
//! fields as a pointer to a struct. A result goes out through a pointer, as a
//! number or a struct, whose texts and lists are buffers the host frees. What
//! comes in and what goes out are different C types: the host owns one and
//! the library made the other. Neither the header nor a binding names a
//! value's own layout.
//!
//! A library is refused whole when one `pub fn` can't cross ([`Shape::of`]):
//! none is left out unsaid.

mod header;
mod ir;
mod python;
mod rust;

use std::collections::HashSet;
use std::path::Path;

use accord_runtime::cabi as status;

use super::{Clang, Report, Solvers, Sources, compile, unsupported};
use crate::Diagnostic;
use crate::syntax::{Enum, Function, Program, Type, Width, default_text};

/// Every status, by the name hosts read, with what it means.
const STATUSES: [(&str, i32, &str); 12] = [
    ("OK", status::OK, "the result is written"),
    ("POINTER", status::POINTER, "a pointer is null or unaligned"),
    ("RANGE", status::RANGE, "a number is outside its type"),
    (
        "VARIANT",
        status::VARIANT,
        "a number or a tag names no variant",
    ),
    ("ENCODING", status::ENCODING, "a text isn't UTF-8"),
    (
        "CHARACTER",
        status::CHARACTER,
        "a text holds a character beyond U+2FFFF, or its length is impossible",
    ),
    (
        "REQUIRES",
        status::REQUIRES,
        "the arguments break a requires",
    ),
    ("STOPPED", status::STOPPED, "an operation can't be computed"),
    ("FAULT", status::FAULT, "the library is at fault"),
    (
        "FOREIGN",
        status::FOREIGN,
        "the buffer to free isn't one the library gave the host",
    ),
    (
        "LENGTH",
        status::LENGTH,
        "a list has more than 4294967295 elements, or its length is impossible",
    ),
    (
        "TYPE",
        status::TYPE,
        "a binding was given a value of another shape; no function returns it",
    ),
];

// The runtime refuses a host's list longer than the proofs assume.
const _: () = assert!(status::LONGEST == crate::obligation::MAX_LENGTH);

/// Words C, C++, Python or Rust keeps, and names a host's own headers can
/// take, which a parameter or field can't be named. Rust writes its other
/// keywords as `r#type`.
const RESERVED: &str = " alignas alignof and and_eq as asm assert async auto await bitand bitor \
    bool break case catch char class compl concept const const_cast consteval constexpr constinit \
    continue co_await co_return co_yield crate decltype def default del delete do double \
    dynamic_cast elif else enum errno except explicit export extern false finally float for friend \
    from global goto if import in inline int int32_t int64_t is lambda linux long mutable \
    namespace new noexcept nonlocal not not_eq nullptr operator or or_eq out pass private \
    protected public raise register reinterpret_cast requires restrict return self short signed \
    size_t sizeof static static_assert static_cast stderr stdin stdout struct super switch \
    template this thread_local throw true try typedef typeid typename typeof uint8_t union unix \
    unsigned using virtual void volatile wchar_t while with xor xor_eq yield ";

/// A library, checked, and its files' contents when all of it is proved.
pub struct Library {
    /// The check of the whole module.
    pub report: Report,
    /// What to write, `None` when an obligation isn't proved or an example
    /// didn't pass.
    pub files: Option<Files>,
}

/// A library's files, before clang links the first.
pub struct Files {
    pub ir: String,
    pub header: String,
    pub python: String,
    pub rust: String,
}

/// A type that crosses.
struct Shape<'a> {
    ty: Type,
    /// Its part of a C or Python name, unique in the library: `quote`,
    /// `list_text`.
    key: String,
    kind: Kind<'a>,
}

/// How a value crosses.
enum Kind<'a> {
    Bool,
    Int(Width),
    /// An enum without fields, as its variant's number.
    Enum(&'a Enum),
    Text,
    List(Box<Shape<'a>>),
    Record(Vec<(&'a str, Shape<'a>)>),
    /// An enum with fields: a tag, then a struct for each variant that has
    /// fields.
    Variant(&'a Enum, Vec<Variant<'a>>),
}

/// A variant of an enum with fields.
struct Variant<'a> {
    name: &'a str,
    /// Its struct's member in C.
    member: String,
    fields: Vec<(&'a str, Shape<'a>)>,
}

impl<'a> Shape<'a> {
    /// How a value of type `ty` crosses, or why it can't.
    fn of(ty: &Type, program: &'a Program) -> Result<Shape<'a>, String> {
        let shape = |key: &str, kind| {
            Ok(Shape {
                ty: ty.clone(),
                key: key.to_string(),
                kind,
            })
        };
        let fields = |owner: &str, fields: &'a [(String, Type)]| {
            fields
                .iter()
                .map(|(field, ty)| {
                    if !identifier(field) {
                        return Err(format!(
                            "the field `{field}` of `{owner}` has a name C, Python or Rust can't use"
                        ));
                    }
                    Shape::of(ty, program)
                        .map(|shape| (field.as_str(), shape))
                        .map_err(|why| format!("in the field `{field}` of `{owner}`, {why}"))
                })
                .collect::<Result<Vec<_>, _>>()
        };
        match ty {
            Type::Bool => shape("bool", Kind::Bool),
            Type::Int(width) => shape(width.name(), Kind::Int(*width)),
            Type::Text => shape("text", Kind::Text),
            Type::List(element) => {
                let element = Shape::of(element, program)?;
                shape(
                    &format!("list_{}", element.key),
                    Kind::List(Box::new(element)),
                )
            }
            Type::Record(name) => {
                let record = program.records.iter().find(|r| r.name == *name);
                let record = record.expect("a declared record");
                shape(&named(name)?, Kind::Record(fields(name, &record.fields)?))
            }
            Type::Enum(name) => {
                let e = program.enums.iter().find(|e| e.name == *name);
                let e = e.expect("a declared enum");
                let key = named(name)?;
                let mut variants: Vec<Variant> = Vec::new();
                for (variant, held) in e.variants.iter().zip(&e.fields) {
                    let member = default_text(variant);
                    let ascii = variant
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_');
                    let clear = held.is_empty()
                        || identifier(&member)
                            && member != "tag"
                            && !variants.iter().any(|v| v.member == member);
                    if !ascii || !clear || variant == "Self" {
                        return Err(format!(
                            "the variant `{variant}` of `{name}` has a name C, Python or Rust can't use"
                        ));
                    }
                    variants.push(Variant {
                        name: variant,
                        member,
                        fields: fields(variant, held)?,
                    });
                }
                if e.has_fields() {
                    shape(&key, Kind::Variant(e, variants))
                } else {
                    shape(&key, Kind::Enum(e))
                }
            }
            other => Err(format!("a value of type `{}` can't cross", other.name())),
        }
    }

    /// The shapes a value of this one holds, directly.
    fn parts(&self) -> Vec<&Shape<'a>> {
        match &self.kind {
            Kind::List(element) => vec![element],
            Kind::Record(fields) => fields.iter().map(|(_, f)| f).collect(),
            Kind::Variant(_, variants) => variants
                .iter()
                .flat_map(|v| v.fields.iter().map(|(_, f)| f))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether it crosses as a number alone.
    fn number(&self) -> bool {
        matches!(self.kind, Kind::Bool | Kind::Int(_) | Kind::Enum(_))
    }

    /// Where a value that went out as `at` holds each buffer the host frees:
    /// its texts and lists, but not those inside a list, which go with it. A
    /// variant that isn't the value's holds null pointers, which are free.
    fn owned(&self, at: &str) -> Vec<String> {
        let within = |at: &str, fields: &[(&str, Shape)]| {
            fields
                .iter()
                .flat_map(|(name, f)| f.owned(&format!("{at}.{name}")))
                .collect::<Vec<_>>()
        };
        match &self.kind {
            Kind::Text | Kind::List(_) => vec![format!("{at}.data")],
            Kind::Record(fields) => within(at, fields),
            Kind::Variant(_, variants) => variants
                .iter()
                .flat_map(|v| within(&format!("{at}.{}", v.member), &v.fields))
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Kind<'_> {
    /// The least and the greatest number it comes in as, and the status of
    /// one outside them.
    fn range(&self) -> (i128, i128, i32) {
        match self {
            Kind::Bool => (0, 1, status::RANGE),
            Kind::Int(width) => (width.min(), width.max(), status::RANGE),
            Kind::Enum(e) => (0, e.variants.len() as i128 - 1, status::VARIANT),
            _ => unreachable!("only a number has a range"),
        }
    }

    /// What it holds, in words.
    fn words(&self) -> String {
        match self {
            Kind::Bool => "0 or 1".to_string(),
            Kind::Int(width) => format!("{} to {}", width.min(), width.max()),
            Kind::Enum(e) => format!("a variant of {}", e.name),
            Kind::Text => "UTF-8".to_string(),
            Kind::List(element) => format!("a list of {}", element.ty.name()),
            Kind::Record(_) => "a record".to_string(),
            Kind::Variant(e, _) => format!("a value of {}", e.name),
        }
    }
}

/// `shapes` and every shape they hold, each once and after those it holds.
fn distinct<'s, 'a: 's>(shapes: impl IntoIterator<Item = &'s Shape<'a>>) -> Vec<&'s Shape<'a>> {
    fn visit<'s, 'a>(shape: &'s Shape<'a>, found: &mut Vec<&'s Shape<'a>>) {
        if found.iter().any(|known| known.key == shape.key) {
            return;
        }
        for part in shape.parts() {
            visit(part, found);
        }
        found.push(shape);
    }
    let mut found = Vec::new();
    for shape in shapes {
        visit(shape, &mut found);
    }
    found
}

/// A type's name in the `snake_case` C names have: `Option<i64>` is
/// `option_i64`, and `review.Verdict` is `review_verdict`.
fn named(name: &str) -> Result<String, String> {
    let snake: String = default_text(name)
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    let parts: Vec<&str> = snake.split('_').filter(|part| !part.is_empty()).collect();
    if snake.is_ascii() && !parts.is_empty() {
        Ok(parts.join("_"))
    } else {
        Err(format!("the type `{name}` has a name C can't use"))
    }
}

/// Names a file declares, each once.
struct Names<'a> {
    library: &'a str,
    taken: HashSet<String>,
}

impl<'a> Names<'a> {
    fn new(library: &'a str) -> Names<'a> {
        Names {
            library,
            taken: HashSet::new(),
        }
    }

    /// `name`, or a refusal when it is taken.
    fn take(&mut self, name: String) -> Result<String, Diagnostic> {
        if self.taken.insert(name.clone()) {
            Ok(name)
        } else {
            Err(refused(format!(
                "two names of the C library `{}` are both `{name}`",
                self.library
            )))
        }
    }
}

/// A refusal of the library as a whole.
fn refused(why: String) -> Diagnostic {
    unsupported(0, usize::MAX, &[], &why)
}

/// A function the library exports, and how its values cross.
struct Exported<'a> {
    index: usize,
    function: &'a Function,
    params: Vec<(&'a str, Shape<'a>)>,
    result: Shape<'a>,
}

/// Checks `sources` and writes every `pub fn` of its root package as a
/// library called `name`, the prefix of every name in it.
pub fn build(sources: &Sources, solvers: &Solvers, name: &str) -> Result<Library, Diagnostic> {
    let (program, names) = crate::package::program_of(sources)?;
    crate::run::check_provided(&program, &names, "accord build")?;
    // The runtime's own symbols start with `accord_`, and a binding called
    // `ctypes` would import itself.
    if !identifier(name) || name == "accord" || name.starts_with("accord_") || name == "ctypes" {
        return Err(refused(format!(
            "`{name}`, from the file's or folder's name, can't start a C library's names: use lower-case letters, digits and `_`, and no word C, Python or Rust keeps"
        )));
    }
    // An imported package's names have a `.`.
    let root = |name: &str| !name.contains('.');
    if let Some(machine) = program.machines.iter().find(|m| m.public && root(&m.name)) {
        return Err(unsupported(
            machine.line,
            machine.file,
            &names,
            &format!(
                "a C library doesn't export the machine `{}` yet",
                machine.name
            ),
        ));
    }
    let exports = program
        .functions
        .iter()
        .enumerate()
        // A spec function is part of the contracts, and never code.
        .filter(|(_, f)| f.public && !f.spec && root(&f.name))
        .map(|(index, function)| exported(&program, &names, index, function))
        .collect::<Result<Vec<_>, _>>()?;
    if exports.is_empty() {
        return Err(Diagnostic::new(
            0,
            "no `pub fn` to export: a C library exports each one",
        ));
    }
    let every = exports
        .iter()
        .flat_map(|e| e.params.iter().map(|(_, s)| s).chain([&e.result]));
    one_type_a_key(every)?;
    let header = header::header(name, &exports)?;
    let rust = rust::rust(name, &exports)?;
    let (report, checked) = crate::evidence::CheckedProgram::for_build(&program, &names, solvers);
    let files = if let Some(checked) = checked {
        Some(Files {
            ir: ir::ir(name, checked, &exports, solvers)?,
            header,
            python: python::python(name, &exports),
            rust,
        })
    } else {
        None
    };
    Ok(Library { report, files })
}

/// Refuses two types whose names in C are the same, such as `List<i64>` and
/// a record called `ListI64`.
fn one_type_a_key<'s, 'a: 's>(
    shapes: impl Iterator<Item = &'s Shape<'a>>,
) -> Result<(), Diagnostic> {
    let mut known: Vec<&Shape> = Vec::new();
    let mut waiting: Vec<&Shape> = shapes.collect();
    while let Some(shape) = waiting.pop() {
        match known.iter().find(|k| k.key == shape.key) {
            Some(same) if same.ty == shape.ty => {}
            Some(other) => {
                return Err(refused(format!(
                    "the types `{}` and `{}` are both `{}` in C",
                    other.ty.name(),
                    shape.ty.name(),
                    shape.key
                )));
            }
            None => {
                known.push(shape);
                waiting.extend(shape.parts());
            }
        }
    }
    Ok(())
}

/// The file a library called `name` is on this system, as linkers look for it.
pub fn file_name(name: &str) -> String {
    format!(
        "{}{name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Compiles the IR at `ir` and links it with the runtime into `library`,
/// which exports what the IR does and nothing of the runtime; otherwise gives
/// clang's own words. On Windows it writes the import library beside it.
pub fn link(clang: &Clang, ir: &Path, library: &Path) -> Result<(), String> {
    let mut flags = vec!["-shared".to_string()];
    if cfg!(target_os = "macos") {
        let file = library.file_name().unwrap_or_default().to_string_lossy();
        flags.push(format!("-Wl,-install_name,@rpath/{file}"));
        // The runtime's symbols are visible, and only the IR's start so.
        let stem = file.strip_prefix("lib").unwrap_or(&file);
        let stem = stem.strip_suffix(".dylib").unwrap_or(stem);
        flags.push(format!("-Wl,-exported_symbol,_{stem}_*"));
    } else if cfg!(not(windows)) {
        flags.push("-fPIC".to_string());
        flags.push("-Wl,--exclude-libs,ALL".to_string());
    }
    let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
    compile(clang, ir, library, &flags)
}

/// Whether `name` is `snake_case` ASCII no language keeps.
fn identifier(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&format!(" {name} "))
}

/// The `pub fn` at `index` as an export, or why it can't be one.
fn exported<'a>(
    program: &'a Program,
    names: &[String],
    index: usize,
    function: &'a Function,
) -> Result<Exported<'a>, Diagnostic> {
    let name = &function.name;
    let refused = |why: String| {
        unsupported(
            function.line,
            function.file,
            names,
            &format!("a C library doesn't export `{name}` yet: {why}"),
        )
    };
    if function.is_runtime() || !function.generic.params.is_empty() {
        return Err(refused(
            "it is generic, or the runtime's, and has no code of its own".to_string(),
        ));
    }
    if !function.effects.is_empty() {
        return Err(refused("it has effects".to_string()));
    }
    if !identifier(name) {
        return Err(refused("C, Python or Rust can't use its name".to_string()));
    }
    let mut params: Vec<(&str, Shape)> = Vec::new();
    // A text's or a list's length is a parameter of its own.
    let mut taken = HashSet::new();
    for (param, ty) in &function.params {
        if !identifier(param) {
            return Err(refused(format!(
                "the parameter `{param}` has a name C, Python or Rust can't use"
            )));
        }
        let shape = Shape::of(ty, program)
            .map_err(|why| refused(format!("in the parameter `{param}`, {why}")))?;
        let length = matches!(shape.kind, Kind::Text | Kind::List(_));
        let length = length.then(|| format!("{param}_length"));
        for given in std::iter::once(param.clone()).chain(length) {
            if taken.contains(&given) {
                return Err(refused(format!("two parameters are both named `{given}`")));
            }
            taken.insert(given);
        }
        params.push((param, shape));
    }
    let result = Shape::of(&function.ret, program)
        .map_err(|why| refused(format!("in the result, {why}")))?;
    Ok(Exported {
        index,
        function,
        params,
        result,
    })
}
