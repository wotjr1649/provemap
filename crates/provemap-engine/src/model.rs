//! Graph facts and their identity (docs/architecture.md §3 "Identity", §6).

use std::fmt;

/// A byte range in the BOM-less UTF-8 text of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

/// `(path, kind, qualified name, ordinal)`: valid for the `(db_epoch, graph_version)` that returned it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymbolKey {
    pub path: String,
    pub kind: String,
    pub qualified_name: String,
    pub ordinal: u32,
}

/// `(path, start byte, end byte, site kind)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SiteKey {
    pub path: String,
    pub span: Span,
    pub kind: String,
}

/// A definition as an extractor reports it; the store assigns its ordinal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub kind: String,
    pub name: String,
    pub qualified_name: String,
    pub name_span: Span,
    pub item_span: Span,
    pub signature: Option<String>,
    pub visibility: Option<String>,
    pub attributes: Vec<String>,
    /// Index of the containing definition in the same file's symbol list.
    pub parent: Option<usize>,
}

/// A reference site: the looked-up name and its qualifier, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub span: Span,
    pub kind: String,
    pub name: String,
    pub qualifier: Option<String>,
}

/// A Markdown heading anchor or explicit id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub anchor: String,
    pub span: Span,
    pub explicit: bool,
    /// Heading text, indexed for search.
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRecord {
    pub path: String,
    /// The assigned language (S5-1): the owner's partition id when a partition owns the file, else the detector's label,
    /// else `unknown`; the language of the symbols and sites of an owned file. Never empty.
    pub language: String,
    /// Whether a partition owns the file; only an owned file may have symbols, sites and anchors. Not stored.
    pub owned: bool,
    pub encoding: String,
    pub size: u64,
    pub mtime_ns: i64,
    /// Physical lines of decoded text. A terminal newline does not add an empty line.
    pub line_count: u32,
    /// Exclusive decoded byte end and newline width per physical line (see index::physical_lines).
    pub line_ends: Vec<u8>,
    /// BLAKE3 of the file bytes, lowercase hex.
    pub hash: String,
    pub parse_status: String,
    pub error_ranges: Vec<Span>,
    /// What the file is for (see [crate::role]).
    pub role: String,
    /// The byte ranges whose definitions are test code whatever the file's role: a Rust `#[cfg(test)]` module.
    pub test_spans: Vec<Span>,
}

/// Everything extraction stores for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFacts {
    pub file: FileRecord,
    pub symbols: Vec<Symbol>,
    pub sites: Vec<Site>,
    pub anchors: Vec<Anchor>,
}

/// One site's resolution. `resolved` has one target, `candidate` 1–10, `unresolved` none and a reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub site: SiteKey,
    pub kind: EdgeKind,
    pub status: Status,
    pub reason: Option<Reason>,
    pub decider: String,
    /// The number of possible targets, kept for `unresolved` with `ambiguous_name`.
    pub count: Option<u32>,
    pub targets: Vec<SymbolKey>,
}

macro_rules! names {
    ($(#[$doc:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &[$name] = &[$($name::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $text),+ }
            }

            pub fn parse(text: &str) -> Option<$name> {
                match text { $($text => Some($name::$variant),)+ _ => None }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

names! {
    /// Edge status (architecture §6).
    Status { Resolved = "resolved", Candidate = "candidate", Unresolved = "unresolved" }
}

names! {
    /// Edge kinds (architecture §6).
    EdgeKind {
        Imports = "imports", Calls = "calls", References = "references", TypeRef = "type_ref",
        Implements = "implements", Extends = "extends", ProcCall = "proc_call", TableRead = "table_read",
        TableWrite = "table_write", ViewUse = "view_use", FunctionCall = "function_call", DocLink = "doc_link",
        DocFile = "doc_file", DocSymbol = "doc_symbol",
    }
}

names! {
    /// The fixed list of reason codes (architecture §6).
    Reason {
        ParseError = "parse_error", ReceiverUnknown = "receiver_unknown", AmbiguousName = "ambiguous_name",
        AmbiguousSchema = "ambiguous_schema", NoSuchTarget = "no_such_target", External = "external",
        DynamicArg = "dynamic_arg", DynamicSqlLiteral = "dynamic_sql_literal",
        DynamicSqlVariable = "dynamic_sql_variable", MacroUnexpanded = "macro_unexpanded", CfgUnknown = "cfg_unknown",
        ShortName = "short_name", MissingFile = "missing_file", MissingAnchor = "missing_anchor",
        CaseMismatch = "case_mismatch", OutsideRoot = "outside_root", LineOutOfRange = "line_out_of_range",
        UnsupportedEncoding = "unsupported_encoding", InputPending = "input_pending", NotExtracted = "not_extracted",
    }
}

impl Edge {
    /// The status rules of architecture §6, as an error message when broken.
    pub fn check(&self) -> Result<(), String> {
        let n = self.targets.len();
        let ok = match self.status {
            Status::Resolved => n == 1,
            Status::Candidate => (1..=10).contains(&n),
            Status::Unresolved => n == 0 && self.reason.is_some(),
        };
        if !ok {
            return Err(format!(
                "{} edge with {n} targets and reason {:?}",
                self.status, self.reason
            ));
        }
        if self.count.is_some()
            != (self.reason == Some(Reason::AmbiguousName) && self.status == Status::Unresolved)
        {
            return Err("count is kept only for unresolved ambiguous_name edges".into());
        }
        Ok(())
    }
}
