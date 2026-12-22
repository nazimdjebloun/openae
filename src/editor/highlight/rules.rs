//! What syntect's labels mean for color: which [`SyntaxRole`] a piece of
//! code takes, from every scope it is inside.
//!
//! The syntaxes come from many hands and name the same thing differently.
//! When a language colors something oddly, print its scopes and add a line
//! to [`RULES`]; the most specific match on the innermost scope wins, as in
//! any TextMate theme.

use std::collections::HashMap;
use std::ops::Range;
use std::str::FromStr;
use std::sync::LazyLock;

use settings::SyntaxRole::{self, *};
use syntect::highlighting::ScopeSelectors;
use syntect::parsing::{MatchPower, Scope, ScopeStack};

/// How a piece of code is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Paint {
    /// In its role's color.
    Role(SyntaxRole),
    /// As plain text, whatever it is inside.
    Text,
    /// Bold prose.
    Strong,
    /// Italic prose.
    Emphasis,
}

/// Scope selectors, by the role they give. Comma-separated; `a b` is a `b`
/// somewhere inside an `a`.
const RULES: &[(Paint, &str)] = &[
    (
        Paint::Role(Comment),
        "comment, punctuation.definition.comment",
    ),
    (
        Paint::Role(String),
        "string, punctuation.definition.string, storage.type.string, string.regexp keyword, \
         string.regexp constant, string.regexp punctuation, string.regexp storage, \
         meta.function-call.arguments.shell, keyword.operator.regexp, \
         meta.link.inline.description, markup.inserted",
    ),
    (
        // What is computed inside a string is code again.
        Paint::Text,
        "meta.interpolation, meta.template.expression, entity.name.module, \
         entity.name.namespace, entity.name.package, support.type.property-name, meta.object-literal.key, \
         constant.other.object.key string, constant.character.entity",
    ),
    (
        Paint::Role(Number),
        "constant.numeric, support.constant.property-value, support.constant.font-name, \
         keyword.other.unit, variable.other.member, variable.other.property, \
         variable.other.object.property, variable.object.property, \
         variable.other.readwrite.member, \
         support.variable.property, variable.language.this",
    ),
    (
        Paint::Role(Constant),
        "constant, support.constant, entity.name.constant, support.type.builtin.ts, \
         support.type.builtin.tsx, variable.parameter.option, \
         variable.parameter.option punctuation, markup.deleted",
    ),
    (
        Paint::Role(Keyword),
        "keyword, storage.modifier, punctuation.definition.keyword, meta.preprocessor, \
         storage.type.function.arrow, storage.type.extends, markup.heading, \
         entity.name.section, punctuation.definition.heading",
    ),
    (
        Paint::Role(Declaration),
        "storage.type.function, storage.type.class, storage.type.struct, storage.type.enum, \
         storage.type.trait, storage.type.interface, storage.type.impl, storage.type.module, \
         storage.type.namespace, storage.type.type, storage.type.union, storage.type.let, \
         storage.type.var, storage.type.const, storage.type.keyword, storage.type.property, \
         storage.type.macro, keyword.declaration, keyword.other.array, \
         storage.type.js, storage.type.ts, storage.type.tsx, support.class.console, \
         entity.other.attribute-name.class.css, \
         entity.other.attribute-name.class.css punctuation.definition.entity",
    ),
    (
        Paint::Role(Type),
        "storage.type, support.type, support.class, entity.name.type, entity.name.class, \
         entity.name.struct, entity.name.enum, entity.name.union, entity.name.trait, \
         entity.name.interface, entity.name.impl, \
         entity.other.inherited-class, storage.modifier.lifetime, variable.other.enummember, \
         meta.class.extends variable, variable.parameter.type, markup.raw.inline, punctuation.definition.raw, \
         constant.other.language-name, entity.other.attribute-name.id.css, \
         entity.other.attribute-name.id.css punctuation.definition.entity",
    ),
    (
        Paint::Role(Function),
        "entity.name.function, entity.type.function, support.function, variable.function, entity.name.macro, \
         support.macro, entity.name.tag, variable.language.super, markup.underline.link, \
         punctuation.definition.list_item, \
         meta.method.declaration storage.type.ts, meta.method.declaration storage.type.tsx, \
         meta.method.declaration storage.type.js",
    ),
    (
        // Again, for a `const` inside a method.
        Paint::Role(Declaration),
        "meta.var.expr storage.type.ts, meta.var.expr storage.type.tsx, \
         meta.var.expr storage.type.js",
    ),
    (
        Paint::Role(Variable),
        "variable, support.variable, punctuation.definition.variable, entity.name.variable, \
         constant.other.database-name, constant.other.table-name, \
         support.type.custom-property, punctuation.definition.custom-property",
    ),
    (
        Paint::Role(Parameter),
        "variable.parameter, variable.annotation, punctuation.decorator, \
         punctuation.definition.annotation, meta.decorator entity.name.function, \
         entity.other.pseudo-class, entity.other.pseudo-element, \
         entity.other.pseudo-class punctuation.definition.entity, \
         entity.other.pseudo-element punctuation.definition.entity, markup.quote",
    ),
    (
        Paint::Role(Attribute),
        "entity.other.attribute-name, entity.other.attribute-name punctuation.definition.entity, \
         meta.mapping.key string, meta.mapping.key punctuation.definition.string, \
         entity.name.tag.yaml, entity.name.tag.toml, entity.name.table, entity.name.label",
    ),
    (
        Paint::Role(Punctuation),
        "punctuation, meta.brace, meta.delimiter, constant.other.placeholder, \
         support.function.test.begin, support.function.test.end, \
         keyword.operator.logical.continue, keyword.operator.accessor, \
         keyword.operator.spread, meta.tag.attributes keyword.operator.assignment, \
         punctuation.definition.annotation.rust, punctuation.definition.annotation.begin, \
         punctuation.definition.annotation.end, keyword.operator.type, \
         keyword.operator.declaration, \
         keyword.operator.bitwise, keyword.operator.rest, keyword.operator.ternary, \
         keyword.operator.other.powershell",
    ),
    (Paint::Strong, "markup.bold, punctuation.definition.bold"),
    (
        Paint::Emphasis,
        "markup.italic, punctuation.definition.italic",
    ),
];

/// Words that say more than their label, which some syntaxes share between
/// `let` and `u32`, or between `&` and `=`.
fn by_spelling(word: &str, paint: Paint) -> Paint {
    let Paint::Role(labeled) = paint else {
        return paint;
    };
    let role = match (labeled, word.trim()) {
        (
            Type | Keyword,
            "let" | "const" | "var" | "val" | "fn" | "fun" | "auto" | "class" | "struct" | "enum"
            | "union" | "interface" | "typename" | "template" | "enum class",
        ) => Declaration,
        (Type, "static") => Keyword,
        (Declaration, "async" | "extends" | "implements" | "throws") => Keyword,
        (Parameter, "self") => Variable,
        (Keyword, "&" | "." | ":") => Punctuation,
        (Punctuation, "->") => Keyword,
        _ => return paint,
    };
    Paint::Role(role)
}

static SELECTORS: LazyLock<Vec<(Paint, ScopeSelectors)>> = LazyLock::new(|| {
    RULES
        .iter()
        .filter_map(|(paint, scopes)| Some((*paint, ScopeSelectors::from_str(scopes).ok()?)))
        .collect()
});

/// The paint for code inside all of `scopes`, or `None` when no rule knows
/// it.
fn paint_of(scopes: &[Scope]) -> Option<Paint> {
    let mut best: Option<(MatchPower, Paint)> = None;
    for (paint, selectors) in SELECTORS.iter() {
        if let Some(power) = selectors.does_match(scopes)
            && best.is_none_or(|(so_far, _)| power >= so_far)
        {
            best = Some((power, *paint));
        }
    }
    best.map(|(_, paint)| paint)
}

/// Languages whose syntaxes leave plain names unlabeled, so that a variable
/// can't be told from a type by its scopes. Their names are read as written.
const BARE_NAMES: &[&str] = &[
    "source.rust",
    "source.python",
    "source.c",
    "source.c++",
    "source.java",
    "source.kotlin",
    "source.swift",
    "source.ruby",
];

/// Whether an unlabeled name inside `scopes` should be read by its spelling.
fn reads_bare_names(scopes: &[Scope]) -> bool {
    scopes
        .iter()
        .rev()
        .map(|scope| scope.build_string())
        .find(|scope| scope.starts_with("source."))
        .is_some_and(|source| {
            BARE_NAMES.iter().any(|bare| {
                source
                    .strip_prefix(bare)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            })
        })
}

/// What the rules said of a scope stack.
#[derive(Clone, Copy)]
enum Known {
    Paint(Paint),
    /// Nothing, in a language of [`BARE_NAMES`].
    Bare,
    Nothing,
}

/// Looks scopes up in the rules, remembering every answer: a file has few
/// different scope stacks and many tokens.
#[derive(Default)]
pub(super) struct Painter {
    known: HashMap<Vec<Scope>, Known>,
}

impl Painter {
    /// Hands `out` the paint of `line[range]`, in parts when it holds names
    /// the syntax said nothing about.
    pub(super) fn paint(
        &mut self,
        line: &str,
        range: Range<usize>,
        scopes: &ScopeStack,
        mut out: impl FnMut(Range<usize>, Paint),
    ) {
        let scopes = scopes.as_slice();
        let known = match self.known.get(scopes) {
            Some(known) => *known,
            None => {
                let known = match paint_of(scopes) {
                    Some(paint) => Known::Paint(paint),
                    None if reads_bare_names(scopes) => Known::Bare,
                    None => Known::Nothing,
                };
                self.known.insert(scopes.to_vec(), known);
                known
            }
        };
        match known {
            Known::Paint(paint) => {
                let paint = by_spelling(&line[range.clone()], paint);
                out(range, paint);
            }
            Known::Bare => bare_names(line, range, out),
            Known::Nothing => {}
        }
    }
}

/// Finds the names in `line[range]` and tells what they are from their
/// spelling and what is next to them.
fn bare_names(line: &str, range: Range<usize>, mut out: impl FnMut(Range<usize>, Paint)) {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let is_mark = |c: char| matches!(c, ',' | ';' | '(' | ')' | '{' | '}' | '[' | ']');
    let (mut at, to) = (range.start, range.end);
    while let Some(start) = line[at..to]
        .find(|c| is_name(c) || is_mark(c))
        .map(|found| at + found)
    {
        if line[start..].starts_with(is_mark) {
            at = start + 1;
            out(start..at, Paint::Role(Punctuation));
            continue;
        }
        let end = line[start..to]
            .find(|c| !is_name(c))
            .map_or(to, |length| start + length);
        out(
            start..end,
            bare_name(&line[..start], &line[start..end], &line[end..]),
        );
        at = end;
    }
}

fn bare_name(before: &str, name: &str, after: &str) -> Paint {
    Paint::Role(if matches!(name, "async" | "await" | "dyn" | "union") {
        Keyword
    } else if name.starts_with(char::is_numeric) {
        Number
    } else if name.len() > 1 && !name.contains(char::is_lowercase) {
        // `MAX`, but not a type parameter's `T`, nor `_`.
        if name.contains(char::is_uppercase) {
            Constant
        } else {
            Variable
        }
    } else if name.starts_with(char::is_uppercase) {
        Type
    } else if after.starts_with('(')
        || after.starts_with("::<")
        || (after.starts_with('!') && !after.starts_with("!="))
    {
        Function
    } else if before.ends_with("::") || after.starts_with("::") {
        // A module in a path.
        return Paint::Text;
    } else if (before.ends_with('.') && !before.ends_with("..")) || before.ends_with("->") {
        Number
    } else {
        Variable
    })
}
