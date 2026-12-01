//! Reading the `DEFINE …` statements returned by `INFO FOR DB` and
//! `INFO FOR TABLE`.
//!
//! Both statements return maps of `name → DEFINE statement` on SurrealDB 2.x
//! and 3.x. That text form is the documented, stable output; the alternative
//! `INFO … STRUCTURE` form is documented as internal and "subject to change
//! without notice" (its keys already differ between releases), so the
//! plugin reads the statements instead. Only the clauses Tabularis can show
//! are extracted; everything else is ignored.

/// The parts of `DEFINE TABLE` the plugin uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableDef {
    pub schemafull: bool,
    /// `TYPE RELATION`: a graph edge table with `in` / `out` fields.
    pub relation: bool,
    /// Tables allowed for `in` / `out` (`IN a | b OUT c`, or `FROM … TO …`).
    pub relation_in: Vec<String>,
    pub relation_out: Vec<String>,
    /// `DEFINE TABLE … AS SELECT …`: a pre-computed table view.
    pub view: bool,
    pub comment: Option<String>,
}

/// The parts of `DEFINE FIELD` the plugin uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldDef {
    /// The `TYPE` clause as written, e.g. `option<int>` or `none | int`.
    pub kind: Option<String>,
    pub default: Option<String>,
    pub readonly: bool,
    /// `VALUE` or `COMPUTED`: the server derives the value.
    pub computed: bool,
    pub comment: Option<String>,
}

/// The parts of `DEFINE FUNCTION` the plugin uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FunctionDef {
    /// The name as it is called, e.g. `fn::math::clamp`.
    pub name: String,
    /// `(name, type)` of each argument, the name without its `$`.
    pub args: Vec<(String, String)>,
    /// The `-> type` clause, when there is one.
    pub returns: Option<String>,
    pub comment: Option<String>,
}

/// The parts of `DEFINE INDEX` the plugin uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexDef {
    pub columns: Vec<String>,
    pub unique: bool,
    pub comment: Option<String>,
}

const TABLE_CLAUSES: &[&str] = &[
    "TYPE",
    "SCHEMAFULL",
    "SCHEMALESS",
    "DROP",
    "CHANGEFEED",
    "PERMISSIONS",
    "COMMENT",
    "AS",
];

const FIELD_CLAUSES: &[&str] = &[
    "ON",
    "TYPE",
    "FLEXIBLE",
    "REFERENCE",
    "DEFAULT",
    "READONLY",
    "VALUE",
    "COMPUTED",
    "ASSERT",
    "PERMISSIONS",
    "COMMENT",
];

const INDEX_CLAUSES: &[&str] = &[
    "ON",
    "FIELDS",
    "COLUMNS",
    "UNIQUE",
    "COUNT",
    "SEARCH",
    "FULLTEXT",
    "MTREE",
    "HNSW",
    "CONCURRENTLY",
    "DEFER",
    "COMMENT",
];

pub fn parse_table(def: &str) -> TableDef {
    let clauses = clauses(def, TABLE_CLAUSES);
    let mut out = TableDef::default();
    for (keyword, value) in &clauses {
        match keyword.as_str() {
            "SCHEMAFULL" => out.schemafull = true,
            "SCHEMALESS" => out.schemafull = false,
            "TYPE" => {
                out.relation = value
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| w.eq_ignore_ascii_case("RELATION"));
                if out.relation {
                    let (ins, outs) = relation_targets(value);
                    out.relation_in = ins;
                    out.relation_out = outs;
                }
            }
            "AS" => out.view = true,
            "COMMENT" => out.comment = unquote_string(value),
            _ => {}
        }
    }
    out
}

pub fn parse_field(def: &str) -> FieldDef {
    let mut out = FieldDef::default();
    for (keyword, value) in clauses(def, FIELD_CLAUSES) {
        match keyword.as_str() {
            "TYPE" => out.kind = non_empty(value),
            "DEFAULT" => {
                let value = value.trim();
                let value = strip_keyword(value, "ALWAYS").unwrap_or(value);
                out.default = non_empty(value.to_string());
            }
            "READONLY" => out.readonly = true,
            "VALUE" | "COMPUTED" => out.computed = true,
            "COMMENT" => out.comment = unquote_string(&value),
            _ => {}
        }
    }
    out
}

pub fn parse_index(def: &str) -> IndexDef {
    let mut out = IndexDef::default();
    for (keyword, value) in clauses(def, INDEX_CLAUSES) {
        match keyword.as_str() {
            "FIELDS" | "COLUMNS" => {
                out.columns = split_top_level_commas(&value)
                    .into_iter()
                    .map(|c| unquote_identifier(c.trim()))
                    .filter(|c| !c.is_empty())
                    .collect();
            }
            "UNIQUE" => out.unique = true,
            "COMMENT" => out.comment = unquote_string(&value),
            _ => {}
        }
    }
    out
}

/// `RELATION IN a | b OUT c ENFORCED` → (["a", "b"], ["c"]).
/// Clauses that can follow a function's body.
const FUNCTION_TAIL_CLAUSES: &[&str] = &[
    "COMMENT",
    "GRAPHQL_ALIAS",
    "GRAPHQL_DEPRECATED",
    "PERMISSIONS",
];

/// Read the statement 2.x and 3.x print for a function:
/// `DEFINE FUNCTION [OVERWRITE | IF NOT EXISTS] fn::a::b($x: int, …) [-> type] { … } [COMMENT …] PERMISSIONS …`.
/// `None` when it has no `fn::` name followed by an argument list.
pub fn parse_function(def: &str) -> Option<FunctionDef> {
    let name_start = Tokens::new(def).find_map(|(tok, _, _)| match tok {
        Tok::Word { upper, start } if upper == "FN" => Some(start),
        Tok::Word { upper, .. } if FUNCTION_PREFIX_WORDS.contains(&upper.as_str()) => None,
        _ => Some(usize::MAX),
    })?;
    if name_start == usize::MAX {
        return None;
    }
    let open = name_start
        + top_level_chars(&def[name_start..], &['('], false)
            .first()?
            .0;
    let close = open + matching_close(&def[open..])?;
    let name = function_name(def[name_start..open].trim())?;

    let args_text = &def[open + 1..close];
    let args = if args_text.trim().is_empty() {
        Vec::new()
    } else {
        split_at(args_text, &top_level_chars(args_text, &[','], true))
            .into_iter()
            .filter_map(function_arg)
            .collect()
    };

    let rest = &def[close + 1..];
    let (block, tail) = function_block(rest);
    let returns = rest.trim_start().strip_prefix("->").and_then(|after| {
        let arrow_end = rest.len() - after.len();
        let end = block.map_or(tail, |(start, _)| start);
        non_empty(rest[arrow_end..end.max(arrow_end)].trim().to_string())
    });
    let comment = clauses(&format!("fn {}", &rest[tail..]), FUNCTION_TAIL_CLAUSES)
        .into_iter()
        .find(|(keyword, _)| keyword == "COMMENT")
        .and_then(|(_, value)| unquote_string(&value));
    Some(FunctionDef {
        name,
        args,
        returns,
        comment,
    })
}

/// Words that can precede a function's `fn::` name.
const FUNCTION_PREFIX_WORDS: &[&str] = &["DEFINE", "FUNCTION", "OVERWRITE", "IF", "NOT", "EXISTS"];

/// `fn::a::b` from the name as printed; 3.x quotes a segment that is a
/// keyword (``fn::`select` ``).
fn function_name(text: &str) -> Option<String> {
    let mut segments = text.split("::");
    if !segments.next()?.eq_ignore_ascii_case("fn") {
        return None;
    }
    let segments: Vec<String> = segments.map(|s| unquote_identifier(s.trim())).collect();
    (!segments.is_empty() && segments.iter().all(|s| !s.is_empty()))
        .then(|| format!("fn::{}", segments.join("::")))
}

/// `$name: type` as `(name, type)`.
fn function_arg(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    let colon = top_level_chars(text, &[':'], true).first()?.0;
    let name = text[..colon].trim();
    let name = unquote_identifier(name.strip_prefix('$').unwrap_or(name));
    let kind = text[colon + 1..].trim().to_string();
    (!name.is_empty()).then_some((name, kind))
}

/// The body after a function's arguments: the last `{ … }` at depth 0
/// before the trailing clauses, as `(start, end)`, and where those clauses
/// start. The last group, because an object return type (`-> { ok: bool }`)
/// is a brace group too.
fn function_block(rest: &str) -> (Option<(usize, usize)>, usize) {
    let mut depth = 0usize;
    let mut group_start = 0;
    let mut block = None;
    for (tok, end, ch) in Tokens::new(rest) {
        match (tok, ch) {
            (Tok::Word { upper, start }, _)
                if depth == 0 && FUNCTION_TAIL_CLAUSES.contains(&upper.as_str()) =>
            {
                return (block, start);
            }
            (Tok::Other, Some(c @ ('(' | '[' | '{'))) => {
                if depth == 0 && c == '{' {
                    group_start = end - 1;
                }
                depth += 1;
            }
            (Tok::Other, Some(c @ (')' | ']' | '}'))) => {
                depth = depth.saturating_sub(1);
                if depth == 0 && c == '}' {
                    block = Some((group_start, end));
                }
            }
            _ => {}
        }
    }
    (block, rest.len())
}

/// The offset just past the bracket that closes the one `s` starts with.
fn matching_close(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (tok, end, ch) in Tokens::new(s) {
        if let (Tok::Other, Some(c)) = (tok, ch) {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(end - 1);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Offsets of `targets` outside quotes and brackets. With `angles`, `<…>`
/// counts as brackets too, so `array<int, 2>` keeps its comma.
fn top_level_chars(s: &str, targets: &[char], angles: bool) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    for (tok, end, ch) in Tokens::new(s) {
        let (Tok::Other, Some(c)) = (tok, ch) else {
            continue;
        };
        if depth == 0 && targets.contains(&c) {
            out.push((end - c.len_utf8(), c));
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            '<' if angles => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '>' if angles => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    out
}

/// `s` split at the given offsets, without the separators.
fn split_at<'a>(s: &'a str, at: &[(usize, char)]) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut last = 0;
    for (i, c) in at {
        parts.push(&s[last..*i]);
        last = i + c.len_utf8();
    }
    parts.push(&s[last..]);
    parts
}

fn relation_targets(type_clause: &str) -> (Vec<String>, Vec<String>) {
    let mut ins = Vec::new();
    let mut outs = Vec::new();
    let mut side: Option<bool> = None; // Some(true) = in, Some(false) = out
    for word in type_clause.split(|c: char| c.is_whitespace() || c == '|') {
        if word.is_empty() {
            continue;
        }
        match word.to_ascii_uppercase().as_str() {
            "RELATION" => {}
            "IN" | "FROM" => side = Some(true),
            "OUT" | "TO" => side = Some(false),
            "ENFORCED" => side = None,
            _ => match side {
                Some(true) => ins.push(unquote_identifier(word)),
                Some(false) => outs.push(unquote_identifier(word)),
                None => {}
            },
        }
    }
    (ins, outs)
}

/// Tables a field type links to: `record<a>`, `option<record<a | b>>`,
/// `none | record<a>`. Arrays and sets of records are not links of the field
/// itself and return nothing; so does a bare `record` (any table).
pub fn record_link_targets(kind: &str) -> Vec<String> {
    let mut k = kind.trim();
    if let Some(inner) = strip_wrapper(k, "option") {
        k = inner;
    }
    let parts: Vec<&str> = split_top_level_pipes(k)
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.eq_ignore_ascii_case("none") && !p.eq_ignore_ascii_case("null"))
        .collect();
    if parts.len() != 1 {
        return Vec::new();
    }
    match strip_wrapper(parts[0], "record") {
        Some(tables) => tables
            .split('|')
            .map(|t| unquote_identifier(t.trim()))
            .filter(|t| !t.is_empty())
            .collect(),
        None => Vec::new(),
    }
}

/// Split a type union on `|` outside angle brackets.
fn split_top_level_pipes(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut last = 0;
    for (i, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                parts.push(&s[last..i]);
                last = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[last..]);
    parts
}

/// `name<inner>` → `inner` (case-insensitive name).
fn strip_wrapper<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let head = s.get(..name.len())?;
    if !head.eq_ignore_ascii_case(name) {
        return None;
    }
    s[name.len()..]
        .trim_start()
        .strip_prefix('<')?
        .strip_suffix('>')
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn strip_keyword<'a>(s: &'a str, keyword: &str) -> Option<&'a str> {
    let head = s.get(..keyword.len())?;
    let rest = &s[keyword.len()..];
    (head.eq_ignore_ascii_case(keyword) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

/// Words that can precede the defined object's name.
const PREFIX_WORDS: &[&str] = &[
    "DEFINE",
    "TABLE",
    "FIELD",
    "INDEX",
    "OVERWRITE",
    "IF",
    "NOT",
    "EXISTS",
];

/// Token positions needed by the clause splitter.
#[derive(Debug)]
enum Tok {
    Word { upper: String, start: usize },
    Other,
}

/// Split a statement into `(KEYWORD, text up to the next keyword)` pairs,
/// considering only keywords at bracket depth 0. Inside a `TYPE` clause
/// angle brackets count as brackets too, so `record<value>` does not end it.
fn clauses(def: &str, keywords: &[&str]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, usize)> = None;
    let mut depth = 0usize;
    let mut angle = 0usize;
    let mut prev_char: Option<char> = None;
    // Clause keywords only count after the statement's own name, so a field
    // called `value` or a table called `type` is not mistaken for a clause.
    let mut name_seen = false;

    for (tok, end, ch) in Tokens::new(def) {
        if !name_seen {
            match &tok {
                Tok::Word { upper, .. } if PREFIX_WORDS.contains(&upper.as_str()) => {}
                _ => name_seen = true,
            }
            prev_char = Some('a');
            continue;
        }
        match tok {
            Tok::Word { upper, start } => {
                let in_type = current.as_ref().is_some_and(|(k, _)| k == "TYPE");
                let is_member = matches!(prev_char, Some(':' | '.' | '$'));
                if depth == 0
                    && (!in_type || angle == 0)
                    && !is_member
                    && keywords.contains(&upper.as_str())
                {
                    if let Some((k, from)) = current.take() {
                        out.push((k, def[from..start].trim().to_string()));
                    }
                    angle = 0;
                    current = Some((upper, end));
                }
                prev_char = Some('a');
            }
            Tok::Other => {
                let in_type = current.as_ref().is_some_and(|(k, _)| k == "TYPE");
                match ch {
                    Some('(' | '[' | '{') => depth += 1,
                    Some(')' | ']' | '}') => depth = depth.saturating_sub(1),
                    Some('<') if in_type => angle += 1,
                    Some('>') if in_type => angle = angle.saturating_sub(1),
                    _ => {}
                }
                if ch.is_some() {
                    prev_char = ch;
                }
            }
        }
    }
    if let Some((k, from)) = current {
        out.push((k, def[from..].trim().to_string()));
    }
    out
}

/// Minimal tokenizer: words, quoted runs (skipped as one token) and single
/// punctuation characters. Yields `(token, end offset, punctuation char)`.
struct Tokens<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Tokens<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }
}

impl Iterator for Tokens<'_> {
    type Item = (Tok, usize, Option<char>);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let ch = self.src[self.pos..].chars().next()?;
            let start = self.pos;
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
                continue;
            }
            if ch.is_alphanumeric() || ch == '_' {
                let len = self.src[start..]
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(self.src.len() - start);
                self.pos += len;
                let upper = self.src[start..self.pos].to_ascii_uppercase();
                return Some((Tok::Word { upper, start }, self.pos, None));
            }
            let close = match ch {
                '\'' | '"' | '`' => Some(ch),
                '⟨' => Some('⟩'),
                _ => None,
            };
            self.pos += ch.len_utf8();
            if let Some(close) = close {
                while let Some(c) = self.src[self.pos..].chars().next() {
                    self.pos += c.len_utf8();
                    if c == '\\' {
                        if let Some(n) = self.src[self.pos..].chars().next() {
                            self.pos += n.len_utf8();
                        }
                    } else if c == close {
                        break;
                    }
                }
                return Some((Tok::Other, self.pos, Some('q')));
            }
            return Some((Tok::Other, self.pos, Some(ch)));
        }
    }
}

/// Split on commas that are not nested in brackets or quotes.
fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut last = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '\'' | '"' | '`' | '⟨' => {
                let close = if c == '⟨' { '⟩' } else { c };
                while let Some((_, n)) = chars.next() {
                    if n == '\\' {
                        chars.next();
                    } else if n == close {
                        break;
                    }
                }
            }
            ',' if depth == 0 => {
                parts.push(&s[last..i]);
                last = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[last..]);
    parts
}

/// Remove backtick or `⟨⟩` quoting from an identifier path segment-wise is
/// not needed for display; only a fully quoted name is unquoted.
fn unquote_identifier(s: &str) -> String {
    if let Some(inner) = s.strip_prefix('`').and_then(|r| r.strip_suffix('`')) {
        return unescape(inner);
    }
    if let Some(inner) = s.strip_prefix('⟨').and_then(|r| r.strip_suffix('⟩')) {
        return unescape(inner);
    }
    s.to_string()
}

/// Read a SurrealQL string literal (`'…'` or `"…"`, optionally `s`-prefixed).
pub fn unquote_string(s: &str) -> Option<String> {
    let s = s.trim();
    let s = s.strip_prefix('s').unwrap_or(s);
    let inner = s
        .strip_prefix('\'')
        .and_then(|r| r.strip_suffix('\''))
        .or_else(|| s.strip_prefix('"').and_then(|r| r.strip_suffix('"')))?;
    Some(unescape(inner))
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Statements below are copied from SurrealDB 3.2.3 `INFO FOR …` output,
    // plus 2.x spellings (FLEXIBLE before TYPE, VALUE <future>, SEARCH).

    #[test]
    fn tables() {
        let t = parse_table(
            "DEFINE TABLE person TYPE ANY SCHEMAFULL COMMENT 'People' PERMISSIONS NONE",
        );
        assert_eq!(
            t,
            TableDef {
                schemafull: true,
                relation: false,
                relation_in: vec![],
                relation_out: vec![],
                view: false,
                comment: Some("People".into())
            }
        );
        let r = parse_table(
            "DEFINE TABLE knows TYPE RELATION IN person OUT person SCHEMALESS PERMISSIONS NONE",
        );
        assert!(r.relation && !r.schemafull);
        assert_eq!(r.relation_in, vec!["person"]);
        assert_eq!(r.relation_out, vec!["person"]);
        let r = parse_table("DEFINE TABLE likes TYPE RELATION FROM person | bot TO post ENFORCED");
        assert_eq!(r.relation_in, vec!["person", "bot"]);
        assert_eq!(r.relation_out, vec!["post"]);
        let odd = parse_table("DEFINE TABLE `odd table` TYPE ANY SCHEMALESS PERMISSIONS NONE");
        assert!(!odd.schemafull && !odd.relation);
        let view = parse_table(
            "DEFINE TABLE adults TYPE NORMAL SCHEMALESS AS SELECT * FROM person WHERE age >= 18 PERMISSIONS NONE",
        );
        assert!(view.view);
        let c = parse_table(r#"DEFINE TABLE t SCHEMAFULL COMMENT "it's \"quoted\"""#);
        assert_eq!(c.comment.as_deref(), Some("it's \"quoted\""));
    }

    #[test]
    fn fields() {
        let f = parse_field("DEFINE FIELD age ON person TYPE none | int PERMISSIONS FULL");
        assert_eq!(f.kind.as_deref(), Some("none | int"));
        assert!(!f.readonly && !f.computed);

        let f = parse_field(
            "DEFINE FIELD tags ON person TYPE array<string> DEFAULT [] PERMISSIONS FULL",
        );
        assert_eq!(f.kind.as_deref(), Some("array<string>"));
        assert_eq!(f.default.as_deref(), Some("[]"));

        let f = parse_field(
            "DEFINE FIELD owner ON doc TYPE option<record<value>> DEFAULT ALWAYS NONE READONLY COMMENT 'who' PERMISSIONS FULL",
        );
        assert_eq!(f.kind.as_deref(), Some("option<record<value>>"));
        assert_eq!(f.default.as_deref(), Some("NONE"));
        assert!(f.readonly);
        assert_eq!(f.comment.as_deref(), Some("who"));

        let f = parse_field("DEFINE FIELD meta ON t FLEXIBLE TYPE object");
        assert_eq!(f.kind.as_deref(), Some("object"));

        let f = parse_field("DEFINE FIELD updated ON t VALUE <future> { time::now() } ASSERT $value < d'2100-01-01' COMMENT 'x'");
        assert!(f.computed);
        assert_eq!(f.kind, None);
        assert_eq!(f.comment.as_deref(), Some("x"));

        let f = parse_field("DEFINE FIELD full ON t COMPUTED string::concat(first, ' ', last)");
        assert!(f.computed);
    }

    #[test]
    fn indexes() {
        let i = parse_index("DEFINE INDEX person_name ON person FIELDS name UNIQUE");
        assert_eq!(i.columns, vec!["name"]);
        assert!(i.unique);
        let i = parse_index("DEFINE INDEX person_city_age ON person FIELDS address.city, age");
        assert_eq!(i.columns, vec!["address.city", "age"]);
        assert!(!i.unique);
        let i = parse_index(
            "DEFINE INDEX ft ON doc FIELDS body SEARCH ANALYZER simple BM25(1.2,0.75) HIGHLIGHTS",
        );
        assert_eq!(i.columns, vec!["body"]);
        let i = parse_index("DEFINE INDEX q ON t COLUMNS `odd field`, ⟨other⟩ COMMENT 'c'");
        assert_eq!(i.columns, vec!["odd field", "other"]);
        assert_eq!(i.comment.as_deref(), Some("c"));
    }

    #[test]
    fn names_that_look_like_keywords() {
        let f = parse_field("DEFINE FIELD value ON t TYPE int");
        assert!(!f.computed);
        assert_eq!(f.kind.as_deref(), Some("int"));
        let f = parse_field("DEFINE FIELD address.type ON t TYPE string");
        assert_eq!(f.kind.as_deref(), Some("string"));
        let t = parse_table("DEFINE TABLE OVERWRITE type SCHEMAFULL");
        assert!(t.schemafull && !t.relation);
        let t = parse_table("DEFINE TABLE `comment` SCHEMAFULL");
        assert!(t.schemafull && t.comment.is_none());
    }

    #[test]
    fn keywords_inside_strings_and_brackets_are_ignored() {
        let f = parse_field("DEFINE FIELD x ON t TYPE string DEFAULT 'COMMENT READONLY' ASSERT string::len($value) > 0");
        assert_eq!(f.default.as_deref(), Some("'COMMENT READONLY'"));
        assert!(!f.readonly);
        assert_eq!(f.comment, None);
    }

    #[test]
    fn record_link_targets_from_types() {
        assert_eq!(record_link_targets("record<person>"), vec!["person"]);
        assert_eq!(
            record_link_targets("option<record<person>>"),
            vec!["person"]
        );
        assert_eq!(record_link_targets("none | record<person>"), vec!["person"]);
        assert_eq!(
            record_link_targets("record<person | bot>"),
            vec!["person", "bot"]
        );
        assert_eq!(
            record_link_targets("record<`odd table`>"),
            vec!["odd table"]
        );
        assert!(record_link_targets("record").is_empty());
        assert!(record_link_targets("array<record<tag>>").is_empty());
        assert!(record_link_targets("string").is_empty());
        assert!(record_link_targets("record<a> | string").is_empty());
    }

    #[test]
    fn unquotes_strings() {
        assert_eq!(unquote_string("'a\\'b'").as_deref(), Some("a'b"));
        assert_eq!(unquote_string("s\"x\"").as_deref(), Some("x"));
        assert_eq!(unquote_string("plain"), None);
    }

    // `DEFINE FUNCTION` as printed by the 2.7 `Display` and 3.3 `ToSql`
    // implementations: `fn::name(`, `$arg: kind` joined by ", ", `) `, an
    // optional `-> kind `, the block, then COMMENT and PERMISSIONS.

    #[test]
    fn functions_with_arguments_a_return_type_and_a_comment() {
        let f = parse_function(
            "DEFINE FUNCTION fn::greet($name: string) -> string { RETURN string::concat('Hello, ', $name); } COMMENT 'Says hello' PERMISSIONS FULL",
        )
        .unwrap();
        assert_eq!(f.name, "fn::greet");
        assert_eq!(f.args, [("name".to_string(), "string".to_string())]);
        assert_eq!(f.returns.as_deref(), Some("string"));
        assert_eq!(f.comment.as_deref(), Some("Says hello"));
    }

    #[test]
    fn functions_without_arguments_return_type_or_comment() {
        let f =
            parse_function("DEFINE FUNCTION fn::now() { RETURN time::now(); } PERMISSIONS FULL")
                .unwrap();
        assert_eq!(f.name, "fn::now");
        assert!(f.args.is_empty());
        assert_eq!(f.returns, None);
        assert_eq!(f.comment, None);
    }

    #[test]
    fn nested_names_generic_types_and_define_options() {
        let f = parse_function(
            "DEFINE FUNCTION OVERWRITE fn::math::clamp($v: number, $range: array<number, 2>, $opt: option<record<person | event>>) -> number { RETURN math::clamp($v, $range[0], $range[1]); } PERMISSIONS WHERE $auth.admin = true",
        )
        .unwrap();
        assert_eq!(f.name, "fn::math::clamp");
        assert_eq!(
            f.args,
            [
                ("v".to_string(), "number".to_string()),
                ("range".to_string(), "array<number, 2>".to_string()),
                (
                    "opt".to_string(),
                    "option<record<person | event>>".to_string()
                ),
            ]
        );
        assert_eq!(f.returns.as_deref(), Some("number"));
        let f =
            parse_function("DEFINE FUNCTION IF NOT EXISTS fn::a() { RETURN 1; } PERMISSIONS NONE")
                .unwrap();
        assert_eq!(f.name, "fn::a");
    }

    #[test]
    fn brackets_and_keywords_inside_strings_and_bodies_are_not_structure() {
        let f = parse_function(
            "DEFINE FUNCTION fn::odd($s: string) { LET $x = \"} ) COMMENT\"; IF $s = '{' { RETURN { comment: 'x' }; }; RETURN $x; } COMMENT 'Has } braces' PERMISSIONS FULL",
        )
        .unwrap();
        assert_eq!(f.args, [("s".to_string(), "string".to_string())]);
        assert_eq!(f.returns, None);
        assert_eq!(f.comment.as_deref(), Some("Has } braces"));
    }

    #[test]
    fn an_object_return_type_is_not_the_body() {
        let f = parse_function(
            "DEFINE FUNCTION fn::status() -> { ok: bool } { RETURN { ok: true }; } PERMISSIONS FULL",
        )
        .unwrap();
        assert_eq!(f.returns.as_deref(), Some("{ ok: bool }"));
    }

    #[test]
    fn quoted_name_segments_and_argument_names() {
        let f = parse_function(
            "DEFINE FUNCTION fn::`select`::⟨two words⟩($`value`: int) { RETURN $value; } PERMISSIONS FULL",
        )
        .unwrap();
        assert_eq!(f.name, "fn::select::two words");
        assert_eq!(f.args, [("value".to_string(), "int".to_string())]);
    }

    #[test]
    fn text_that_is_not_a_function_definition_is_none() {
        assert_eq!(parse_function("DEFINE TABLE person SCHEMAFULL"), None);
        assert_eq!(parse_function("DEFINE FUNCTION fn::broken"), None);
        assert_eq!(parse_function(""), None);
    }
}
