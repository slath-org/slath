// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Splits an expression into tokens.

use super::compare::text_to_number;
use super::{Error, MAX_LENGTH};

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Token {
    /// `(`, `&&`, `==`, and the like.
    Symbol(&'static str),
    Number(f64),
    Text(String),
    Bool(bool),
    Null,
    Name(String),
}

#[derive(Debug, Clone)]
pub(super) struct Lexeme {
    pub token: Token,
    /// As written, for messages.
    pub text: String,
    pub at: usize,
}

/// Longer symbols come before those they start with.
const SYMBOLS: [&str; 16] = [
    "&&", "||", "==", "!=", ">=", "<=", "(", ")", "[", "]", ",", ".", "!", ">", "<", "*",
];

pub(super) fn unexpected(text: &str, at: usize) -> Error {
    Error::at(format!("Unexpected symbol: '{text}'"), at)
}

pub(super) fn tokens(input: &str) -> Result<Vec<Lexeme>, Error> {
    let chars: Vec<char> = input.chars().collect();
    if chars.len() > MAX_LENGTH {
        return Err(Error::at(
            format!("Exceeded max expression length {MAX_LENGTH}"),
            0,
        ));
    }
    let mut lexemes: Vec<Lexeme> = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        if matches!(c, ' ' | '\t' | '\r' | '\n') {
            at += 1;
            continue;
        }
        let previous = lexemes.last().map(|l| &l.token);
        let after_dot = previous == Some(&Token::Symbol("."));
        // A dot after something with members reaches into it; elsewhere it
        // starts a number.
        let member_dot = matches!(
            previous,
            Some(Token::Name(_) | Token::Symbol("]" | ")" | "*"))
        );
        let (token, end) = if c == '\'' {
            text(&chars, at)?
        } else if c.is_ascii_digit() || matches!(c, '+' | '-') || (c == '.' && !member_dot) {
            number(&chars, at)?
        } else if let Some(symbol) = SYMBOLS.iter().find(|s| starts_with(&chars, at, s)) {
            (Token::Symbol(symbol), at + symbol.len())
        } else {
            word(&chars, at, after_dot)?
        };
        lexemes.push(Lexeme {
            token,
            text: chars[at..end].iter().collect(),
            at,
        });
        at = end;
    }
    Ok(lexemes)
}

fn starts_with(chars: &[char], at: usize, symbol: &str) -> bool {
    symbol
        .chars()
        .enumerate()
        .all(|(i, c)| chars.get(at + i) == Some(&c))
}

/// The end of the word that starts at `at`; its first character always
/// belongs to it, so an illegal one shows in the message.
fn word_end(chars: &[char], at: usize, is_boundary: impl Fn(char) -> bool) -> usize {
    (at + 1..chars.len())
        .find(|&i| is_boundary(chars[i]))
        .unwrap_or(chars.len())
}

fn is_boundary(c: char) -> bool {
    c.is_whitespace() || "([)],.!><=&|".contains(c)
}

fn number(chars: &[char], at: usize) -> Result<(Token, usize), Error> {
    let end = word_end(chars, at, |c| c != '.' && is_boundary(c));
    let text: String = chars[at..end].iter().collect();
    let value = text_to_number(&text);
    if value.is_nan() {
        return Err(unexpected(&text, at));
    }
    Ok((Token::Number(value), end))
}

fn text(chars: &[char], start: usize) -> Result<(Token, usize), Error> {
    let mut value = String::new();
    let mut at = start + 1;
    loop {
        match (chars.get(at), chars.get(at + 1)) {
            (Some('\''), Some('\'')) => {
                value.push('\'');
                at += 2;
            }
            (Some('\''), _) => return Ok((Token::Text(value), at + 1)),
            (Some(&c), _) => {
                value.push(c);
                at += 1;
            }
            (None, _) => {
                let text: String = chars[start..].iter().collect();
                return Err(unexpected(&text, start));
            }
        }
    }
}

fn word(chars: &[char], at: usize, after_dot: bool) -> Result<(Token, usize), Error> {
    let end = word_end(chars, at, is_boundary);
    let word: String = chars[at..end].iter().collect();
    let legal = word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    if !legal {
        return Err(unexpected(&word, at));
    }
    let token = match word.as_str() {
        _ if after_dot => Token::Name(word),
        "true" => Token::Bool(true),
        "false" => Token::Bool(false),
        "null" => Token::Null,
        "NaN" => Token::Number(f64::NAN),
        "Infinity" => Token::Number(f64::INFINITY),
        _ => Token::Name(word),
    };
    Ok((token, end))
}
