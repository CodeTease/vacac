use std::fmt;
use std::path::Path;

const TAB_WIDTH: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceSpan {
    pub line: usize,
    pub column: usize,
    pub end_column: usize,
    pub file: Option<usize>,
}

/// One source file registered with the compiler, indexed by `SourceSpan::file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub path: String,
    pub text: String,
    /// The file came from the embedded standard library rather than the
    /// user's project, so edits must never be suggested for it.
    pub embedded: bool,
    /// The path round-tripped through UTF-8, so an edit can name it exactly.
    pub lossless_path: bool,
}

impl SourceFile {
    pub fn disk(path: &Path, text: impl Into<String>) -> Self {
        Self {
            path: path.display().to_string(),
            text: text.into(),
            embedded: false,
            lossless_path: path.to_str().is_some(),
        }
    }

    pub fn embedded(path: String, text: impl Into<String>) -> Self {
        Self {
            path,
            text: text.into(),
            embedded: true,
            lossless_path: true,
        }
    }
}

/// How much confidence to put in a suggested edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applicability {
    /// The edit is a local, unambiguous correction.
    MachineApplicable,
    /// The edit is plausible but the user may have intended something else.
    MaybeIncorrect,
}

impl Applicability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MachineApplicable => "machine_applicable",
            Self::MaybeIncorrect => "maybe_incorrect",
        }
    }
}

/// A source location together with the excerpt needed to render it.
///
/// Attachments are created with a span alone and filled in later, once the
/// compiler's source table is available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLocation {
    pub span: SourceSpan,
    pub file: Option<String>,
    pub source_line: Option<String>,
    pub from_disk: bool,
    pub lossless_path: bool,
}

impl SourceLocation {
    pub fn new(span: SourceSpan) -> Self {
        Self {
            span,
            file: None,
            source_line: None,
            from_disk: false,
            lossless_path: false,
        }
    }

    fn attach(&mut self, sources: &[SourceFile]) {
        let Some(source_id) = self.span.file else {
            return;
        };
        let Some(source) = sources.get(source_id) else {
            return;
        };
        self.file = Some(source.path.clone());
        self.source_line = source_line(&source.text, self.span.line).map(str::to_owned);
        self.from_disk = !source.embedded;
        self.lossless_path = source.lossless_path;
    }
}

/// A concrete replacement, insertion, or deletion in one source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub location: SourceLocation,
    pub expected: String,
    pub replacement: String,
}

impl TextEdit {
    /// Replace `span` with `replacement`, requiring the source text there to
    /// equal `expected`.
    pub fn new(
        span: SourceSpan,
        expected: impl Into<String>,
        replacement: impl Into<String>,
    ) -> Self {
        Self {
            location: SourceLocation::new(span),
            expected: expected.into(),
            replacement: replacement.into(),
        }
    }

    /// Insert `replacement` at a zero-width span.
    pub fn insertion(span: SourceSpan, replacement: impl Into<String>) -> Self {
        Self::new(span, "", replacement)
    }

    /// True when the edit names a lossless disk path and its expected text
    /// matches the exact source snapshot the diagnostic was produced from.
    pub fn is_verified(&self) -> bool {
        let Some(line) = &self.location.source_line else {
            return false;
        };
        if !self.location.from_disk || !self.location.lossless_path {
            return false;
        }
        edit_matches(line, self.location.span, &self.expected)
    }
}

/// A related source location that explains the primary diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub message: String,
    pub location: Option<SourceLocation>,
}

/// A help message, optionally carrying an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suggestion {
    Help {
        message: String,
    },
    Fix {
        message: String,
        applicability: Applicability,
        edit: TextEdit,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub file: Option<String>,
    pub span: Option<SourceSpan>,
    pub source_id: Option<usize>,
    pub source_line: Option<String>,
    pub notes: Vec<Note>,
    pub suggestions: Vec<Suggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticSet {
    pub diagnostics: Vec<Diagnostic>,
}

impl DiagnosticSet {
    pub fn new(diagnostics: Vec<Diagnostic>) -> Self {
        Self { diagnostics }
    }
}

impl From<Diagnostic> for DiagnosticSet {
    fn from(diagnostic: Diagnostic) -> Self {
        Self::new(vec![diagnostic])
    }
}

impl From<String> for DiagnosticSet {
    fn from(message: String) -> Self {
        Diagnostic::new(message).into()
    }
}

impl From<&str> for DiagnosticSet {
    fn from(message: &str) -> Self {
        Diagnostic::new(message).into()
    }
}

impl Diagnostic {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file: None,
            span: None,
            source_id: None,
            source_line: None,
            notes: Vec::new(),
            suggestions: Vec::new(),
        }
    }

    pub fn at(span: SourceSpan, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file: None,
            span: Some(span),
            source_id: span.file,
            source_line: None,
            notes: Vec::new(),
            suggestions: Vec::new(),
        }
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    /// Replace the primary location without discarding attached context.
    pub fn with_span(mut self, span: SourceSpan) -> Self {
        self.span = Some(span);
        self.source_id = span.file;
        self.source_line = None;
        self
    }

    /// Replace the primary message without discarding attached context.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub fn with_note(mut self, message: impl Into<String>) -> Self {
        self.notes.push(Note {
            message: message.into(),
            location: None,
        });
        self
    }

    pub fn with_note_at(mut self, span: SourceSpan, message: impl Into<String>) -> Self {
        self.notes.push(Note {
            message: message.into(),
            location: Some(SourceLocation::new(span)),
        });
        self
    }

    pub fn with_help(mut self, message: impl Into<String>) -> Self {
        self.suggestions.push(Suggestion::Help {
            message: message.into(),
        });
        self
    }

    pub fn with_fix(
        mut self,
        message: impl Into<String>,
        applicability: Applicability,
        edit: TextEdit,
    ) -> Self {
        self.suggestions.push(Suggestion::Fix {
            message: message.into(),
            applicability,
            edit,
        });
        self
    }

    /// Fill the primary, note, and edit locations from the compiler's source
    /// table. Attachments whose file is absent keep their span only and are
    /// rendered without an excerpt or a machine edit.
    pub fn with_sources(mut self, sources: &[SourceFile]) -> Self {
        let primary_id = self
            .source_id
            .or_else(|| self.span.and_then(|span| span.file));
        if let Some(source) = primary_id.and_then(|source_id| sources.get(source_id)) {
            self.file = Some(source.path.clone());
            self.source_line = self
                .span
                .filter(|span| span.file == primary_id)
                .and_then(|span| source_line(&source.text, span.line))
                .map(str::to_owned);
        }
        for note in &mut self.notes {
            if let Some(location) = &mut note.location {
                location.attach(sources);
            }
        }
        for suggestion in &mut self.suggestions {
            if let Suggestion::Fix { edit, .. } = suggestion {
                edit.location.attach(sources);
            }
        }
        self
    }

    pub fn render_human(&self) -> String {
        let mut rendered = match (&self.file, self.span) {
            (Some(file), Some(span)) => {
                format!("{file}:{}:{}: {}", span.line, span.column, self.message)
            }
            (Some(file), None) => format!("{file}: {}", self.message),
            (None, Some(span)) => {
                format!("line {}:{}: {}", span.line, span.column, self.message)
            }
            (None, None) => self.message.clone(),
        };
        if let (Some(source_line), Some(span)) = (&self.source_line, self.span) {
            rendered.push_str(&render_excerpt(
                source_line,
                span.line,
                span.column,
                span.end_column,
            ));
        }
        for note in &self.notes {
            rendered.push_str(&format!("\nnote: {}", note.message));
            if let Some(location) = &note.location {
                rendered.push_str(&render_location_header(location));
                if let Some(source_line) = &location.source_line {
                    rendered.push_str(&render_excerpt(
                        source_line,
                        location.span.line,
                        location.span.column,
                        location.span.end_column,
                    ));
                }
            }
        }
        for suggestion in &self.suggestions {
            match suggestion {
                Suggestion::Help { message } => {
                    rendered.push_str(&format!("\nhelp: {message}"));
                }
                Suggestion::Fix { message, edit, .. } => {
                    rendered.push_str(&format!("\nhelp: {message}"));
                    if edit.is_verified() {
                        rendered.push_str(&render_location_header(&edit.location));
                        if let Some(source_line) = &edit.location.source_line {
                            rendered.push_str(&render_excerpt(
                                source_line,
                                edit.location.span.line,
                                edit.location.span.column,
                                edit.location.span.end_column,
                            ));
                        }
                    }
                }
            }
        }
        rendered
    }

    pub fn render_json(&self) -> String {
        let mut rendered = format!(
            "{{\"severity\":\"error\",\"file\":{},\"line\":{},\"column\":{},\"end_column\":{},\"message\":{}",
            self.file
                .as_deref()
                .map_or_else(|| "null".to_owned(), json_string),
            self.span
                .map_or("null".to_owned(), |span| span.line.to_string()),
            self.span
                .map_or("null".to_owned(), |span| span.column.to_string()),
            self.span
                .map_or("null".to_owned(), |span| span.end_column.to_string()),
            json_string(&self.message)
        );
        if !self.notes.is_empty() {
            rendered.push_str(",\"notes\":[");
            for (index, note) in self.notes.iter().enumerate() {
                if index > 0 {
                    rendered.push(',');
                }
                rendered.push_str(&render_note_json(note));
            }
            rendered.push(']');
        }
        if !self.suggestions.is_empty() {
            rendered.push_str(",\"suggestions\":[");
            for (index, suggestion) in self.suggestions.iter().enumerate() {
                if index > 0 {
                    rendered.push(',');
                }
                rendered.push_str(&render_suggestion_json(suggestion));
            }
            rendered.push(']');
        }
        rendered.push('}');
        rendered
    }
}

/// The shared diagnostic for a `let`-bound reference. Both semantic analysis
/// and the backend defensive checks use it so the advice stays identical.
pub(crate) fn immutable_reference_binding(span: crate::ast::Span) -> Diagnostic {
    let span = SourceSpan::from(span);
    Diagnostic::at(span, "reference bindings must be immutable")
        .with_help("reference bindings use `const`; `let` bindings are mutable")
        .with_fix(
            "change `let` to `const`",
            Applicability::MaybeIncorrect,
            TextEdit::new(span, "let", "const"),
        )
}

fn render_note_json(note: &Note) -> String {
    let mut rendered = format!("{{\"message\":{}", json_string(&note.message));
    if let Some(location) = &note.location {
        rendered.push_str(&format!(",\"location\":{}", render_location_json(location)));
    }
    rendered.push('}');
    rendered
}

fn render_suggestion_json(suggestion: &Suggestion) -> String {
    match suggestion {
        Suggestion::Help { message } => format!("{{\"message\":{}}}", json_string(message)),
        Suggestion::Fix {
            message,
            applicability,
            edit,
        } if edit.is_verified() => format!(
            "{{\"message\":{},\"applicability\":{},\"edit\":{}}}",
            json_string(message),
            json_string(applicability.as_str()),
            render_edit_json(edit)
        ),
        Suggestion::Fix { message, .. } => {
            format!("{{\"message\":{}}}", json_string(message))
        }
    }
}

fn render_location_json(location: &SourceLocation) -> String {
    format!(
        "{{\"file\":{},\"line\":{},\"column\":{},\"end_column\":{}}}",
        location
            .file
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string),
        location.span.line,
        location.span.column,
        location.span.end_column
    )
}

fn render_edit_json(edit: &TextEdit) -> String {
    format!(
        "{{\"file\":{},\"line\":{},\"column\":{},\"end_column\":{},\"expected\":{},\"replacement\":{}}}",
        edit.location
            .file
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string),
        edit.location.span.line,
        edit.location.span.column,
        edit.location.span.end_column,
        json_string(&edit.expected),
        json_string(&edit.replacement)
    )
}

fn render_location_header(location: &SourceLocation) -> String {
    match &location.file {
        Some(file) => format!(
            "\n  --> {file}:{}:{}",
            location.span.line, location.span.column
        ),
        None => format!(
            "\n  --> line {}:{}",
            location.span.line, location.span.column
        ),
    }
}

/// Render one source excerpt with a caret underline.
fn render_excerpt(source_line: &str, line: usize, column: usize, end_column: usize) -> String {
    let gutter_width = line.to_string().len();
    let (source_line, columns) = expand_tabs(source_line);
    let start = columns
        .get(column.saturating_sub(1))
        .copied()
        .unwrap_or_else(|| source_line.chars().count());
    let end = columns
        .get(end_column.saturating_sub(1))
        .copied()
        .unwrap_or_else(|| source_line.chars().count());
    let marker = format!(
        "{}{}",
        " ".repeat(start),
        "^".repeat(end.saturating_sub(start).max(1))
    );
    format!(
        "\n {line:>gutter_width$} | {source_line}\n {:>gutter_width$} | {marker}",
        ""
    )
}

impl From<crate::ast::Span> for SourceSpan {
    fn from(span: crate::ast::Span) -> Self {
        Self {
            line: span.line,
            column: span.column,
            end_column: span.end_column,
            file: span.file,
        }
    }
}

impl From<&crate::ast::Span> for SourceSpan {
    fn from(span: &crate::ast::Span) -> Self {
        (*span).into()
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.render_human())
    }
}

impl From<String> for Diagnostic {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for Diagnostic {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

fn json_string(input: &str) -> String {
    let mut output = String::with_capacity(input.len() + 2);
    output.push('"');
    for character in input.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            character if character.is_control() => {
                output.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => output.push(character),
        }
    }
    output.push('"');
    output
}

fn source_line(source: &str, line: usize) -> Option<&str> {
    line.checked_sub(1)
        .and_then(|index| source.lines().nth(index))
}

/// Convert a one-based Unicode scalar column to a UTF-8 byte offset. A column
/// one past the last character is valid so insertions can target end of line.
fn byte_offset(line: &str, column: usize) -> Option<usize> {
    let index = column.checked_sub(1)?;
    for (count, (offset, _)) in line.char_indices().enumerate() {
        if count == index {
            return Some(offset);
        }
    }
    (line.chars().count() == index).then_some(line.len())
}

fn edit_matches(line: &str, span: SourceSpan, expected: &str) -> bool {
    if span.line == 0 || span.column == 0 || span.end_column < span.column {
        return false;
    }
    let (Some(start), Some(end)) = (
        byte_offset(line, span.column),
        byte_offset(line, span.end_column),
    ) else {
        return false;
    };
    line.get(start..end) == Some(expected)
}

/// Expand tabs at four-column stops and return the display boundary for every
/// Unicode scalar-value column used by the lexer/parser spans.
fn expand_tabs(input: &str) -> (String, Vec<usize>) {
    let mut output = String::with_capacity(input.len());
    let mut columns = Vec::with_capacity(input.chars().count() + 1);
    let mut display_column = 0;
    columns.push(display_column);
    for character in input.chars() {
        if character == '\t' {
            let width = TAB_WIDTH - display_column % TAB_WIDTH;
            output.push_str(&" ".repeat(width));
            display_column += width;
        } else {
            output.push(character);
            display_column += 1;
        }
        columns.push(display_column);
    }
    (output, columns)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(path: &str, text: &str) -> Vec<SourceFile> {
        vec![SourceFile::disk(Path::new(path), text)]
    }

    #[test]
    fn json_contract_has_stable_fields_and_nulls_for_missing_location() {
        let message = format!(
            "quote: {} slash: {} newline:{} tab:{} control:{}",
            '"', '\\', '\n', '\t', '\u{0001}'
        );
        let diagnostic = Diagnostic::new(message);
        assert_eq!(
            diagnostic.render_json(),
            r#"{"severity":"error","file":null,"line":null,"column":null,"end_column":null,"message":"quote: \" slash: \\ newline:\n tab:\t control:\u0001"}"#
        );
    }

    #[test]
    fn human_underlines_expand_tabs_and_count_unicode_scalars() {
        let source = "\n\n\tλx\t;";
        let diagnostic = Diagnostic::at(
            SourceSpan {
                line: 3,
                column: 2,
                end_column: 3,
                file: Some(0),
            },
            "unexpected token",
        )
        .with_sources(&sources("test.vca", source));
        let rendered = diagnostic.render_human();
        assert!(rendered.contains(" 3 |     λx  ;"), "{rendered}");
        assert!(rendered.contains("   |     ^"), "{rendered}");
    }

    #[test]
    fn human_underlines_expand_tabs_inside_the_span() {
        let diagnostic = Diagnostic::at(
            SourceSpan {
                line: 1,
                column: 2,
                end_column: 3,
                file: Some(0),
            },
            "bad token",
        )
        .with_sources(&sources("test.vca", "a\tb"));
        let rendered = diagnostic.render_human();
        assert!(rendered.contains(" 1 | a   b"), "{rendered}");
        assert!(rendered.contains("   |  ^^^"), "{rendered}");
    }

    #[test]
    fn notes_and_verified_fixes_render_locations_and_excerpts() {
        let source = "let value = 1\nreturn value;";
        let span = SourceSpan {
            line: 2,
            column: 1,
            end_column: 7,
            file: Some(0),
        };
        let insertion = SourceSpan {
            line: 1,
            column: 14,
            end_column: 14,
            file: Some(0),
        };
        let diagnostic = Diagnostic::at(span, "expected `;`, found `return`")
            .with_note_at(
                SourceSpan {
                    line: 1,
                    column: 5,
                    end_column: 10,
                    file: Some(0),
                },
                "previous binding starts here",
            )
            .with_fix(
                "insert `;` after this binding",
                Applicability::MachineApplicable,
                TextEdit::insertion(insertion, ";"),
            )
            .with_help("bindings, not expressions, come first")
            .with_sources(&sources("main.vca", source));
        let rendered = diagnostic.render_human();
        assert!(rendered.contains("note: previous binding starts here"));
        assert!(rendered.contains("  --> main.vca:1:5"));
        assert!(rendered.contains("help: insert `;` after this binding"));
        assert!(rendered.contains("  --> main.vca:1:14"), "{rendered}");
        assert!(rendered.contains(" 1 | let value = 1"), "{rendered}");
        assert!(rendered.contains("   |              ^"), "{rendered}");
        assert!(rendered.contains("help: bindings, not expressions, come first"));
    }

    #[test]
    fn json_attaches_notes_and_fix_edits_only_when_requested() {
        let span = SourceSpan {
            line: 1,
            column: 8,
            end_column: 11,
            file: Some(0),
        };
        let diagnostic = Diagnostic::at(span, "struct `Pair` has no field `lef`")
            .with_note("expected one of: left, right")
            .with_fix(
                "replace `lef` with `left`",
                Applicability::MaybeIncorrect,
                TextEdit::new(span, "lef", "left"),
            )
            .with_sources(&sources("main.vca", "Pair { lef: 1 }"));
        let rendered = diagnostic.render_json();
        assert!(rendered.contains("\"notes\":[{\"message\":\"expected one of: left, right\"}]"));
        assert!(rendered.contains("\"applicability\":\"maybe_incorrect\""));
        assert!(rendered.contains(
            "\"edit\":{\"file\":\"main.vca\",\"line\":1,\"column\":8,\"end_column\":11,\"expected\":\"lef\",\"replacement\":\"left\"}"
        ));
        assert!(rendered.ends_with("]}"));
    }

    #[test]
    fn unverified_fixes_degrade_to_help_without_an_edit() {
        let span = SourceSpan {
            line: 1,
            column: 1,
            end_column: 4,
            file: Some(0),
        };
        let fix = |span| TextEdit::new(span, "let", "const");
        let mismatch = Diagnostic::at(span, "boom")
            .with_fix(
                "replace `let` with `const`",
                Applicability::MaybeIncorrect,
                fix(span),
            )
            .with_sources(&sources("main.vca", "var x = 1"));
        let unattached = Diagnostic::at(span, "boom").with_fix(
            "replace `let` with `const`",
            Applicability::MaybeIncorrect,
            fix(span),
        );
        for (diagnostic, file) in [(mismatch, "\"main.vca\""), (unattached, "null")] {
            let human = diagnostic.render_human();
            assert!(
                human.contains("help: replace `let` with `const`"),
                "{human}"
            );
            assert!(!human.contains("  --> "), "{human}");
            assert_eq!(
                diagnostic.render_json(),
                format!(
                    "{{\"severity\":\"error\",\"file\":{file},\"line\":1,\"column\":1,\"end_column\":4,\"message\":\"boom\",\"suggestions\":[{{\"message\":\"replace `let` with `const`\"}}]}}"
                )
            );
        }
    }

    #[test]
    fn embedded_sources_never_produce_edits() {
        let sources = vec![SourceFile::embedded(
            "<stdlib>/std/x.vca".into(),
            "let value = 1",
        )];
        let span = SourceSpan {
            line: 1,
            column: 1,
            end_column: 4,
            file: Some(0),
        };
        let diagnostic = Diagnostic::at(span, "boom")
            .with_fix(
                "change `let` to `const`",
                Applicability::MachineApplicable,
                TextEdit::new(span, "let", "const"),
            )
            .with_sources(&sources);
        assert!(!diagnostic.render_human().contains("  --> "));
        assert!(!diagnostic.render_json().contains("\"edit\""));
    }

    #[test]
    fn multiline_and_out_of_range_edits_are_not_verified() {
        let line = "let value = 1";
        let span = |column, end_column| SourceSpan {
            line: 1,
            column,
            end_column,
            file: Some(0),
        };
        assert!(edit_matches(line, span(5, 10), "value"));
        assert!(edit_matches(line, span(14, 14), ""));
        assert!(!edit_matches(line, span(15, 15), ""));
        assert!(!edit_matches(line, span(0, 1), ""));
        assert!(!edit_matches(line, span(10, 5), ""));
        assert!(!edit_matches(line, span(5, 10), "other"));
    }

    #[test]
    fn zero_width_insertions_render_one_caret_at_end_of_line() {
        let diagnostic = Diagnostic::at(
            SourceSpan {
                line: 1,
                column: 14,
                end_column: 14,
                file: Some(0),
            },
            "missing semicolon",
        )
        .with_sources(&sources("main.vca", "let value = 1"));
        let rendered = diagnostic.render_human();
        assert!(rendered.contains("   |              ^"), "{rendered}");
    }
}
