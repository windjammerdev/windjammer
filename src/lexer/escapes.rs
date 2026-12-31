//! Backslash escapes of string and char literals (SPEC-LEX-008, SPEC-LEX-010, SPEC-LEX-016): the one place that
//! decides what `\c` means. An escape the language does not have is refused, never read as some other text:
//! `"\xFF"` used to be the three characters `xFF`, and `"\d"` the letter `d`, with no diagnostic.

use super::{Lexer, Token};

/// The literal an escape stands in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::lexer) enum Quote {
    String,
    Char,
}

impl Quote {
    fn literal(self) -> &'static str {
        match self {
            Quote::String => "a string",
            Quote::Char => "a char literal",
        }
    }
}

/// An escape the language does not have: where its backslash is, and the diagnostic.
pub(in crate::lexer) struct BadEscape {
    at: (usize, usize),
    message: String,
}

/// The character of a one-letter escape. `\$` and `\{` keep `${` from starting an interpolation (SPEC-LEX-009), so
/// only a string has them.
fn simple_escape(c: char, quote: Quote) -> Option<char> {
    match c {
        'n' => Some('\n'),
        't' => Some('\t'),
        'r' => Some('\r'),
        '0' => Some('\0'),
        '\\' | '"' | '\'' => Some(c),
        '$' | '{' if quote == Quote::String => Some(c),
        _ => None,
    }
}

impl Lexer {
    /// The cursor is on a backslash. Consumes the escape and returns the character it denotes, or why it denotes none.
    pub(in crate::lexer) fn read_escape(&mut self, quote: Quote) -> Result<char, BadEscape> {
        let at = (self.line, self.column);
        self.advance();
        let refuse = |message: String| Err(BadEscape { at, message });
        // A literal that ends here is unterminated, and its reader says so.
        let Some(c) = self.current_char else {
            return refuse("a `\\` with nothing after it".to_string());
        };
        if let Some(known) = simple_escape(c, quote) {
            self.advance();
            return Ok(known);
        }
        match c {
            'u' if self.peek(1) == Some('{') => self.read_code_point().or_else(refuse),
            'u' => {
                let message = self.bare_unicode_escape_message(quote);
                self.advance();
                refuse(message)
            }
            'x' => {
                let message = self.hex_escape_message(quote);
                self.advance();
                refuse(message)
            }
            _ => {
                self.advance();
                refuse(unknown_escape_message(c, quote))
            }
        }
    }

    /// The cursor is on the `u` of `\u{`: one to six hex digits and `}` name a Unicode scalar value.
    fn read_code_point(&mut self) -> Result<char, String> {
        self.advance();
        self.advance();
        let mut digits = String::new();
        while let Some(c) = self.current_char.filter(char::is_ascii_alphanumeric) {
            digits.push(c);
            self.advance();
        }
        if self.current_char != Some('}') {
            return Err(format!("`\\u{{{digits}` has no closing `}}`: write one to six hex digits, such as `\\u{{e9}}`"));
        }
        self.advance();
        if !(1..=6).contains(&digits.len()) || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("`\\u{{{digits}}}` is not a character: `\\u{{..}}` takes one to six hex digits, such as `\\u{{e9}}`"));
        }
        u32::from_str_radix(&digits, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| format!("`\\u{{{digits}}}` is not a character: code points run from 0 to 10ffff, without d800 to dfff"))
    }

    /// The hex digits after the `x` or `u` under the cursor, at most `max` of them.
    fn hex_digits_after(&self, max: usize) -> String {
        (1..=max)
            .map_while(|i| self.peek(i).filter(char::is_ascii_hexdigit))
            .collect()
    }

    /// `\u00e9`, the JSON and JavaScript spelling.
    fn bare_unicode_escape_message(&self, quote: Quote) -> String {
        let digits = self.hex_digits_after(4);
        let literal = quote.literal();
        let named = u32::from_str_radix(&digits, 16)
            .ok()
            .and_then(char::from_u32)
            .filter(|_| digits.len() == 4);
        match named {
            Some(c) if quote == Quote::Char => format!("unknown escape `\\u{digits}` in {literal}: write `\\u{{{:x}}}`", c as u32),
            Some(c) => format!(
                "unknown escape `\\u{digits}` in {literal}: write `\\u{{{:x}}}` for the character, or `\\\\u{digits}` for a \
                 backslash and `u{digits}`",
                c as u32
            ),
            None => format!("unknown escape `\\u` in {literal}: a character is written by its code point, such as `\\u{{e9}}`"),
        }
    }

    /// `\xNN`: Windjammer has no byte escapes, because a string is UTF-8 text and not every byte is a character.
    fn hex_escape_message(&self, quote: Quote) -> String {
        let digits = self.hex_digits_after(2);
        let literal = quote.literal();
        match u8::from_str_radix(&digits, 16).ok().filter(|_| digits.len() == 2) {
            Some(b) if b.is_ascii() => format!("unknown escape `\\x{digits}` in {literal}: write `\\u{{{b:x}}}`"),
            Some(b) => format!(
                "unknown escape `\\x{digits}` in {literal}: text holds characters, not bytes; `\\u{{{b:x}}}` is the character \
                 U+{b:04X} (two bytes in UTF-8), and raw bytes belong in a `Vec<u8>`"
            ),
            None => format!("unknown escape `\\x` in {literal}: a character is written by its code point, such as `\\u{{41}}`"),
        }
    }

    /// The token for a literal with an escape the language does not have. The diagnostic describes the first one,
    /// stands at its backslash and says how many more follow in the same literal.
    pub(in crate::lexer) fn refuse_escape(&mut self, first: BadEscape, more: usize) -> Token {
        self.problem_at = Some(first.at);
        Token::Invalid(match more {
            0 => first.message,
            1 => format!(
                "{} (and 1 more unknown escape in this literal)",
                first.message
            ),
            _ => format!(
                "{} (and {more} more unknown escapes in this literal)",
                first.message
            ),
        })
    }
}

fn unknown_escape_message(c: char, quote: Quote) -> String {
    let literal = quote.literal();
    match c {
        '\n' | '\r' => "a `\\` at the end of a line does not join it to the next one: delete it (a string may span lines), or \
                        join two strings with `+`"
            .to_string(),
        c if c.is_control() || c.is_whitespace() => {
            format!("unknown escape `\\` before {c:?} in {literal}: write `\\\\` for a backslash, or delete it")
        }
        c if quote == Quote::Char => format!("unknown escape `\\{c}` in {literal}: write `{c}` alone"),
        c => format!("unknown escape `\\{c}` in {literal}: write `\\\\{c}` for a backslash and `{c}`, or `{c}` alone"),
    }
}
