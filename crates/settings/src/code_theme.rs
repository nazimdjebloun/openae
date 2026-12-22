//! The colors a theme can set for code and git, besides its interface roles.
//! All optional: a theme that leaves one out gets a color worked out from
//! the rest of its palette. The theme editor doesn't offer them, but every
//! copy of a theme keeps them.

use serde::{Deserialize, Serialize};

use crate::theme::normalize_hex;

/// What a piece of code is, as far as its color goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxRole {
    /// `if`, `return`, `match`, `use`, and operators like `=` and `+`.
    Keyword,
    /// `fn`, `let`, `const`, `struct`, `class`.
    Declaration,
    /// Type names, built in or not.
    Type,
    /// Functions, methods and HTML tags.
    Function,
    /// Strings, with their quotes.
    String,
    /// Numbers and properties.
    Number,
    /// `true`, `false`, `null` and named constants.
    Constant,
    /// Variables.
    Variable,
    /// Parameters and decorators.
    Parameter,
    /// HTML attributes and the keys of data files.
    Attribute,
    /// Brackets, commas, dots and semicolons.
    Punctuation,
    /// Comments.
    Comment,
}

impl SyntaxRole {
    /// Every role, in the order [`SyntaxThemeColors`] lists them.
    pub const ALL: [Self; 12] = [
        Self::Keyword,
        Self::Declaration,
        Self::Type,
        Self::Function,
        Self::String,
        Self::Number,
        Self::Constant,
        Self::Variable,
        Self::Parameter,
        Self::Attribute,
        Self::Punctuation,
        Self::Comment,
    ];
}

/// Optional hex colors for code, by [`SyntaxRole`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyntaxThemeColors {
    /// Color for [`SyntaxRole::Keyword`].
    pub keyword: Option<String>,
    /// Color for [`SyntaxRole::Declaration`].
    pub declaration: Option<String>,
    /// Color for [`SyntaxRole::Type`].
    #[serde(rename = "type")]
    pub type_: Option<String>,
    /// Color for [`SyntaxRole::Function`].
    pub function: Option<String>,
    /// Color for [`SyntaxRole::String`].
    pub string: Option<String>,
    /// Color for [`SyntaxRole::Number`].
    pub number: Option<String>,
    /// Color for [`SyntaxRole::Constant`].
    pub constant: Option<String>,
    /// Color for [`SyntaxRole::Variable`].
    pub variable: Option<String>,
    /// Color for [`SyntaxRole::Parameter`].
    pub parameter: Option<String>,
    /// Color for [`SyntaxRole::Attribute`].
    pub attribute: Option<String>,
    /// Color for [`SyntaxRole::Punctuation`].
    pub punctuation: Option<String>,
    /// Color for [`SyntaxRole::Comment`].
    pub comment: Option<String>,
}

impl SyntaxThemeColors {
    /// The hex color for `role`, if the theme sets one.
    pub fn get(&self, role: SyntaxRole) -> Option<&str> {
        match role {
            SyntaxRole::Keyword => &self.keyword,
            SyntaxRole::Declaration => &self.declaration,
            SyntaxRole::Type => &self.type_,
            SyntaxRole::Function => &self.function,
            SyntaxRole::String => &self.string,
            SyntaxRole::Number => &self.number,
            SyntaxRole::Constant => &self.constant,
            SyntaxRole::Variable => &self.variable,
            SyntaxRole::Parameter => &self.parameter,
            SyntaxRole::Attribute => &self.attribute,
            SyntaxRole::Punctuation => &self.punctuation,
            SyntaxRole::Comment => &self.comment,
        }
        .as_deref()
    }

    pub(crate) fn slots(&mut self) -> [&mut Option<String>; 12] {
        [
            &mut self.keyword,
            &mut self.declaration,
            &mut self.type_,
            &mut self.function,
            &mut self.string,
            &mut self.number,
            &mut self.constant,
            &mut self.variable,
            &mut self.parameter,
            &mut self.attribute,
            &mut self.punctuation,
            &mut self.comment,
        ]
    }
}

/// Optional hex colors for the states git gives a file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitThemeColors {
    /// Changed since the last commit.
    pub modified: Option<String>,
    /// New and staged.
    pub added: Option<String>,
    /// Deleted.
    pub deleted: Option<String>,
    /// Renamed or moved.
    pub renamed: Option<String>,
    /// New and not tracked yet.
    pub untracked: Option<String>,
    /// Left in conflict by a merge.
    pub conflicted: Option<String>,
}

impl GitThemeColors {
    pub(crate) fn slots(&mut self) -> [&mut Option<String>; 6] {
        [
            &mut self.modified,
            &mut self.added,
            &mut self.deleted,
            &mut self.renamed,
            &mut self.untracked,
            &mut self.conflicted,
        ]
    }
}

/// Canonicalizes every color in `slots`, dropping the ones that aren't.
pub(crate) fn normalize_slots<'a>(slots: impl IntoIterator<Item = &'a mut Option<String>>) {
    for slot in slots {
        *slot = slot.as_deref().and_then(normalize_hex);
    }
}
