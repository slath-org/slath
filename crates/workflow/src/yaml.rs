// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Reads YAML strictly, keeping where everything stands.
//!
//! Types are those of YAML 1.2, so `on` and `no` are text. What makes a file
//! read differently from how it looks is an error: a key given twice, a merge
//! key, a tag, or a second document.

use std::collections::HashMap;

use saphyr_parser::{Event, Marker, Parser, ScalarStyle, ScanError};

use crate::expr::Value;
use crate::problem::Problems;
use crate::{Position, Problem};

/// The largest file, in bytes.
pub const MAX_BYTES: usize = 512 * 1024;
/// The most values a file may hold once its aliases are replaced.
pub const MAX_NODES: usize = 50_000;
/// How much text the aliases of a file may repeat, in bytes.
pub const MAX_REPEATED_BYTES: usize = MAX_BYTES;
/// How deeply lists and mappings may nest.
pub const MAX_DEPTH: usize = 50;

/// A value and where it starts.
#[derive(Debug, Clone)]
pub struct Node {
    pub at: Position,
    pub content: Content,
}

#[derive(Debug, Clone)]
pub enum Content {
    /// Text, a number, a truth value, or nothing.
    Scalar(Scalar),
    List(Vec<Node>),
    /// In the order of the file; no key occurs twice.
    Map(Vec<(Key, Node)>),
}

#[derive(Debug, Clone)]
pub struct Scalar {
    pub value: Value,
    /// As written, without quotes: `1.10`, whose value is 1.1.
    pub text: String,
    written: Written,
}

/// How a text stands in the file, to find a place inside it.
#[derive(Debug, Clone, Copy)]
enum Written {
    /// On one line, character by character, from here.
    Exactly(Position),
    /// Line by line, from this line on and behind this indentation.
    Lines { first: usize, indent: usize },
    /// Folded or with escapes; it starts here.
    Changed(Position),
}

impl Scalar {
    /// Where the file has the character at this offset, or as near as can
    /// be told.
    pub fn position(&self, offset: usize) -> Position {
        match self.written {
            Written::Exactly(Position { line, column }) => Position {
                line,
                column: column + offset,
            },
            Written::Lines { first, indent } => {
                let mut at = Position {
                    line: first,
                    column: indent + 1,
                };
                for c in self.text.chars().take(offset) {
                    if c == '\n' {
                        at.line += 1;
                        at.column = indent + 1;
                    } else {
                        at.column += 1;
                    }
                }
                at
            }
            Written::Changed(at) => at,
        }
    }
}

/// How `text` stands between two places of a file with these lines.
fn written(
    text: &str,
    style: ScalarStyle,
    (start, end): (Marker, Marker),
    lines: &[&str],
) -> Written {
    let quotes = match style {
        ScalarStyle::Plain => 0,
        ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => 1,
        ScalarStyle::Literal => {
            let spaces = |line: &str| line.len() - line.trim_start_matches(' ').len();
            // The first line with text tells the indentation, less the
            // spaces that belong to the text.
            let inside = lines.get(start.line()..).unwrap_or_default();
            let in_file = inside.iter().find(|line| !line.trim().is_empty());
            let in_text = text.lines().find(|line| !line.trim().is_empty());
            let indent = in_file.map_or(0, |line| spaces(line));
            return Written::Lines {
                first: start.line() + 1,
                indent: indent - in_text.map_or(0, spaces).min(indent),
            };
        }
        ScalarStyle::Folded => return Written::Changed(position(start)),
    };
    let Position { line, column } = position(start);
    if end.index() - start.index() == text.chars().count() + 2 * quotes {
        let column = column + quotes;
        return Written::Exactly(Position { line, column });
    }
    Written::Changed(Position { line, column })
}

#[derive(Debug, Clone)]
pub struct Key {
    pub at: Position,
    pub name: String,
}

/// Reads a file with one document. All problems are reported, except that
/// reading stops where the file isn't YAML.
pub fn read(text: &str) -> Result<Node, Vec<Problem>> {
    let start = Position { line: 1, column: 1 };
    if text.len() > MAX_BYTES {
        let message = format!("the file is larger than {} KiB", MAX_BYTES / 1024);
        return Err(vec![Problem::error(start, message)]);
    }
    let mut reader = Reader::default();
    if let Err(problem) = reader.read(text) {
        reader.problems.push(problem);
    }
    if !reader.problems.is_empty() {
        return Err(reader.problems.into_list());
    }
    reader
        .root
        .ok_or_else(|| vec![Problem::error(start, "the file is empty")])
}

/// A list or mapping that hasn't ended yet.
struct Open {
    at: Position,
    anchor: usize,
    items: Items,
    /// Values in it, and levels below it.
    nodes: usize,
    depth: usize,
}

enum Items {
    List(Vec<Node>),
    Map {
        entries: Vec<(Key, Node)>,
        /// The key whose value comes next.
        key: Option<Key>,
        /// The line of each key.
        lines: HashMap<String, usize>,
    },
}

/// A value other places can repeat, with its size.
struct Anchored {
    node: Node,
    bytes: usize,
    nodes: usize,
    depth: usize,
}

#[derive(Default)]
struct Reader {
    open: Vec<Open>,
    anchors: HashMap<usize, Anchored>,
    root: Option<Node>,
    documents: usize,
    /// Values read so far, with those that aliases repeat.
    nodes: usize,
    /// How much text the aliases read so far repeat.
    repeated: usize,
    problems: Problems,
}

impl Reader {
    fn read(&mut self, text: &str) -> Result<(), Problem> {
        let lines: Vec<&str> = text.lines().collect();
        for event in Parser::new_from_str(text) {
            let (event, span) = event.map_err(|e| not_yaml(&e))?;
            let at = position(span.start);
            match event {
                Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => {}
                Event::DocumentStart(_) => {
                    self.documents += 1;
                    if self.documents > 1 {
                        return Err(Problem::error(at, "a file holds only one document"));
                    }
                }
                Event::Scalar(text, style, anchor, tag) => {
                    self.check_tag(at, tag.is_some());
                    if text.contains('\0') {
                        let message = "a text can't contain the null character (`\\0`)";
                        self.problems.push(Problem::error(at, message));
                    }
                    let scalar = Scalar {
                        value: match style {
                            ScalarStyle::Plain => plain(&text),
                            _ => text.as_ref().into(),
                        },
                        written: written(&text, style, (span.start, span.end), &lines),
                        text: text.into_owned(),
                    };
                    let content = Content::Scalar(scalar);
                    self.add(Node { at, content }, anchor, 1, 0)?;
                }
                Event::SequenceStart(anchor, tag) => {
                    self.check_tag(at, tag.is_some());
                    self.begin(at, anchor, Items::List(Vec::new()))?;
                }
                Event::MappingStart(anchor, tag) => {
                    self.check_tag(at, tag.is_some());
                    let items = Items::Map {
                        entries: Vec::new(),
                        key: None,
                        lines: HashMap::new(),
                    };
                    self.begin(at, anchor, items)?;
                }
                Event::SequenceEnd | Event::MappingEnd => self.end()?,
                Event::Alias(anchor) => {
                    let Some(repeated) = self.anchors.get(&anchor) else {
                        return Err(Problem::error(at, "this alias would contain itself"));
                    };
                    let (nodes, depth) = (repeated.nodes, repeated.depth);
                    self.check_size(at, nodes, depth)?;
                    self.repeated += repeated.bytes;
                    if self.repeated > MAX_REPEATED_BYTES {
                        let limit = MAX_REPEATED_BYTES / 1024;
                        let message = format!("the aliases repeat more than {limit} KiB of text");
                        return Err(Problem::error(at, message));
                    }
                    // It keeps the place where it's written out: that's
                    // where a problem in it has to be fixed.
                    let node = repeated.node.clone();
                    self.add(node, 0, nodes, depth)?;
                }
            }
        }
        Ok(())
    }

    fn check_tag(&mut self, at: Position, tagged: bool) {
        if tagged {
            let message = "tags (`!…`) aren't supported; quote a value to make it text";
            self.problems.push(Problem::error(at, message));
        }
    }

    fn check_size(&self, at: Position, nodes: usize, depth: usize) -> Result<(), Problem> {
        if self.nodes + nodes > MAX_NODES {
            let message = format!("the file holds more than {MAX_NODES} values");
            return Err(Problem::error(at, message));
        }
        if self.open.len() + depth > MAX_DEPTH {
            let message = format!("the file nests more than {MAX_DEPTH} levels deep");
            return Err(Problem::error(at, message));
        }
        Ok(())
    }

    fn begin(&mut self, at: Position, anchor: usize, items: Items) -> Result<(), Problem> {
        self.check_size(at, 1, 1)?;
        self.open.push(Open {
            at,
            anchor,
            items,
            nodes: 1,
            depth: 1,
        });
        Ok(())
    }

    fn end(&mut self) -> Result<(), Problem> {
        let Some(open) = self.open.pop() else {
            return Ok(());
        };
        let content = match open.items {
            Items::List(items) => Content::List(items),
            Items::Map { entries, .. } => Content::Map(entries),
        };
        // Its items are counted already.
        self.nodes -= open.nodes - 1;
        let node = Node {
            at: open.at,
            content,
        };
        self.add(node, open.anchor, open.nodes, open.depth)
    }

    /// Puts a value where the file has it.
    fn add(
        &mut self,
        node: Node,
        anchor: usize,
        nodes: usize,
        depth: usize,
    ) -> Result<(), Problem> {
        self.check_size(node.at, nodes, depth)?;
        self.nodes += nodes;
        if anchor != 0 {
            let node = node.clone();
            let bytes = text_bytes(&node);
            let anchored = Anchored {
                node,
                bytes,
                nodes,
                depth,
            };
            self.anchors.insert(anchor, anchored);
        }
        let Some(open) = self.open.last_mut() else {
            self.root = Some(node);
            return Ok(());
        };
        open.nodes += nodes;
        open.depth = open.depth.max(depth + 1);
        match &mut open.items {
            Items::List(items) => items.push(node),
            Items::Map {
                key: key @ None,
                lines,
                ..
            } => {
                let at = node.at;
                let Content::Scalar(Scalar { text: name, .. }) = node.content else {
                    return Err(Problem::error(at, "a key must be text"));
                };
                if name == "<<" {
                    let message = "merge keys (`<<`) aren't supported; repeat the entries";
                    self.problems.push(Problem::error(at, message));
                } else if let Some(line) = lines.insert(name.clone(), at.line) {
                    let message = format!("`{name}` is already given in line {line}");
                    self.problems.push(Problem::error(at, message));
                }
                *key = Some(Key { at, name });
            }
            Items::Map { entries, key, .. } => {
                entries.extend(key.take().map(|key| (key, node)));
            }
        }
        Ok(())
    }
}

/// How much text a value holds, its keys included.
fn text_bytes(node: &Node) -> usize {
    match &node.content {
        Content::Scalar(scalar) => scalar.text.len(),
        Content::List(items) => items.iter().map(text_bytes).sum(),
        Content::Map(entries) => entries
            .iter()
            .map(|(key, node)| key.name.len() + text_bytes(node))
            .sum(),
    }
}

fn position(marker: Marker) -> Position {
    Position {
        line: marker.line(),
        column: marker.col() + 1,
    }
}

fn not_yaml(error: &ScanError) -> Problem {
    Problem::error(
        position(*error.marker()),
        format!("not valid YAML: {}", error.info()),
    )
}

/// The value of text without quotes, by YAML 1.2's core schema.
fn plain(text: &str) -> Value {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return true.into(),
        "false" | "False" | "FALSE" => return false.into(),
        ".nan" | ".NaN" | ".NAN" => return f64::NAN.into(),
        _ => {}
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if matches!(unsigned, ".inf" | ".Inf" | ".INF") {
        let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
        return (sign * f64::INFINITY).into();
    }
    // `e5` and `.` aren't numbers, and neither is `0x` with a sign.
    let digits = unsigned.strip_prefix('.').unwrap_or(unsigned);
    let number = if digits.starts_with(|c: char| c.is_ascii_digit()) {
        crate::expr::text_to_number(text)
    } else {
        f64::NAN
    };
    if number.is_nan() {
        text.into()
    } else {
        number.into()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// The file as JSON, for comparing.
    fn json(text: &str) -> String {
        fn value(node: &Node) -> Value {
            match &node.content {
                Content::Scalar(scalar) => scalar.value.clone(),
                Content::List(items) => items.iter().map(value).collect::<Vec<_>>().into(),
                Content::Map(entries) => entries
                    .iter()
                    .map(|(key, node)| (key.name.as_str(), value(node)))
                    .collect::<crate::expr::Object>()
                    .into(),
            }
        }
        let json = value(&read(text).unwrap()).to_json();
        json.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn problems(text: &str) -> Vec<String> {
        let problems = read(text).unwrap_err();
        problems.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn plain_text_has_the_types_of_yaml_1_2() {
        assert_eq!(
            json("[on, no, yes, true, ~, null, 1.10, 0x1F, 0o17, 017, -3, .5, 1e3]"),
            "[ \"on\", \"no\", \"yes\", true, null, null, 1.1, 31, 15, 17, -3, 0.5, 1000 ]"
        );
        assert_eq!(
            json("['1', \"true\", -0x1, 1_000, 12:30, 2026-12-22, Infinity, e5, ., 1.2.3]"),
            "[ \"1\", \"true\", \"-0x1\", \"1_000\", \"12:30\", \"2026-12-22\", \"Infinity\", \
             \"e5\", \".\", \"1.2.3\" ]"
        );
    }

    #[test]
    fn everything_keeps_its_place() {
        let node = read("on: push\njobs:\n  ü: [a,  b]\n").unwrap();
        let Content::Map(top) = node.content else {
            panic!("not a mapping")
        };
        let (key, jobs) = &top[1];
        assert_eq!((key.at.line, key.at.column), (2, 1));
        let Content::Map(jobs) = &jobs.content else {
            panic!("not a mapping")
        };
        let Content::List(items) = &jobs[0].1.content else {
            panic!("not a list")
        };
        assert_eq!((items[1].at.line, items[1].at.column), (3, 11));
    }

    #[test]
    fn a_place_inside_a_text_is_found() {
        for (text, offset, line, column) in [
            ("a: b $x  # c", 2, 1, 6),
            ("a: 'b $x'", 2, 1, 7),
            ("a: \"b $x\"", 2, 1, 7),
            ("a: 'it''s $x'", 5, 1, 4),
            ("a: b\n  $x", 2, 1, 4),
            ("a: |\n  b\n\n  c $x\nc: d", 5, 4, 5),
            ("a: |2\n\n    b\n   $x", 6, 4, 4),
            ("a: >-\n  b\n  $x", 2, 1, 4),
        ] {
            let Content::Map(top) = read(text).unwrap().content else {
                panic!("not a mapping")
            };
            let Content::Scalar(scalar) = &top[0].1.content else {
                panic!("not a scalar")
            };
            let at = scalar.position(offset);
            assert_eq!((at.line, at.column), (line, column), "{text}");
        }
    }

    #[test]
    fn numbers_keep_how_they_were_written() {
        let Content::Scalar(version) = read("3.10").unwrap().content else {
            panic!("not a scalar")
        };
        assert_eq!(version.text, "3.10");
        assert_eq!(version.value.to_text().as_ref(), "3.1");
    }

    #[test]
    fn conf_ci_05_yaml_every_surprise_is_reported_with_its_place() {
        assert_eq!(
            problems("a: 1\nb: !!str 2\na: 3\nc:\n  <<: {x: 1}\n"),
            [
                "2:4: error: tags (`!…`) aren't supported; quote a value to make it text",
                "3:1: error: `a` is already given in line 1",
                "5:3: error: merge keys (`<<`) aren't supported; repeat the entries",
            ]
        );
        assert_eq!(
            problems("a: 1\n---\nb: 2\n"),
            ["2:1: error: a file holds only one document"]
        );
        assert_eq!(problems("? [a]\n: b\n"), ["1:3: error: a key must be text"]);
        assert_eq!(problems("# nothing\n"), ["1:1: error: the file is empty"]);
        // No variable or argument of a program can hold it.
        assert_eq!(
            problems("a: [b, \"c\\0\"]\n\"\\x00\": d\n"),
            [
                "1:8: error: a text can't contain the null character (`\\0`)",
                "2:1: error: a text can't contain the null character (`\\0`)",
            ]
        );
        let [broken] = &problems("a: [1,\nb: 2")[..] else {
            panic!("not one problem")
        };
        assert!(broken.contains("error: not valid YAML: "), "{broken}");
    }

    #[test]
    fn aliases_repeat_a_value() {
        assert_eq!(
            json("a: &x {k: [1]}\nb: *x\nc: &y t\n*y : u\n"),
            "{ \"a\": { \"k\": [ 1 ] }, \"b\": { \"k\": [ 1 ] }, \"c\": \"t\", \"t\": \"u\" }"
        );
        assert_eq!(
            problems("a: &x [*x]"),
            ["1:8: error: this alias would contain itself"]
        );
    }

    #[test]
    fn conf_ci_05_yaml_a_small_file_cannot_grow_without_limit() {
        use std::fmt::Write;
        let mut wide = "a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n".to_owned();
        let mut deep = "a0: &a0 [x]\n".to_owned();
        for i in 1..60 {
            let alias = format!("*a{}", i - 1);
            let ten = [alias.as_str(); 10].join(", ");
            writeln!(wide, "a{i}: &a{i} [{ten}]").unwrap();
            writeln!(deep, "a{i}: &a{i} [{alias}]").unwrap();
        }
        assert!(problems(&wide)[0].contains("more than 50000 values"));
        assert!(problems(&deep)[0].contains("more than 50 levels"));
        let brackets = "[".repeat(100_000);
        assert_eq!(problems(&brackets).len(), 1);
        assert!(problems(&"x".repeat(MAX_BYTES + 1))[0].contains("larger than 512 KiB"));
        // Few values, but a long one many times: 1,000 times 100 KiB.
        let long = "x".repeat(100 * 1024);
        let text = format!("a: &a {long}\nb: [{}]\n", "*a, ".repeat(1000));
        let found = problems(&text);
        assert!(
            found[0].contains("repeat more than 512 KiB"),
            "{}",
            found[0]
        );
        assert!(read(&format!("a: &a {long}\nb: [*a, *a]\n")).is_ok());
    }
}
