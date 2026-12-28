// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reads the files of issue templates: Markdown with keys between two
//! `---` lines, and their configuration, both in GitHub's format.

use slath_workflow::expr::Value;
use slath_workflow::yaml::{self, Content, Key, Node};

/// The most characters of a name.
const NAME: usize = 100;
/// The most characters of the sentence beside a name.
const ABOUT: usize = 300;

/// What a new issue starts from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueTemplate {
    /// The name of its file without `.md`.
    pub id: String,
    pub name: String,
    pub about: String,
    pub title: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub body: String,
}

/// Another place to go instead of opening an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactLink {
    pub name: String,
    pub about: String,
    pub to: LinkTo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTo {
    /// An `https`, `http`, or `mailto` address.
    Address(String),
    /// A file on the default branch.
    File(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueConfig {
    pub allows_blank: bool,
    pub links: Vec<ContactLink>,
}

impl Default for IssueConfig {
    fn default() -> Self {
        Self {
            allows_blank: true,
            links: Vec::new(),
        }
    }
}

/// Something in a file that doesn't work as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mistake {
    /// The path of the file.
    pub file: String,
    pub line: Option<usize>,
    pub message: String,
    /// The file isn't used at all.
    pub is_fatal: bool,
}

/// Collects the mistakes in one file.
struct Reading<'a> {
    file: &'a str,
    /// Lines of the file before the part that's read.
    before: usize,
    mistakes: Vec<Mistake>,
}

impl Reading<'_> {
    fn report(&mut self, line: usize, message: String, is_fatal: bool) {
        self.mistakes.push(Mistake {
            file: self.file.to_owned(),
            line: Some(self.before + line),
            message,
            is_fatal,
        });
    }

    fn wrong(&mut self, node: &Node, message: String) {
        self.report(node.at.line, message, true);
    }

    fn entries<'n>(&mut self, node: &'n Node, known: &[&str]) -> &'n [(Key, Node)] {
        let entries = match &node.content {
            Content::Map(entries) => entries.as_slice(),
            _ if is_null(node) => &[],
            _ => {
                self.wrong(node, "Expected keys with values (`name: Bug`).".to_owned());
                &[]
            }
        };
        for (key, _) in entries {
            if !known.contains(&key.name.as_str()) {
                let message = format!("`{}` has no effect here.", key.name);
                self.report(key.at.line, message, false);
            }
        }
        entries
    }

    fn text(&mut self, entries: &[(Key, Node)], key: &str, most: usize) -> String {
        let Some(node) = value(entries, key) else {
            return String::new();
        };
        let Content::Scalar(scalar) = &node.content else {
            self.wrong(node, format!("`{key}` must be a text."));
            return String::new();
        };
        let text = scalar.text.trim();
        if text.chars().count() > most {
            let message = format!("`{key}` has more than {most} characters.");
            self.wrong(node, message);
        }
        if text.contains(char::is_control) {
            self.wrong(node, format!("`{key}` must be a single line."));
        }
        text.to_owned()
    }

    fn required(&mut self, node: &Node, entries: &[(Key, Node)], key: &str, most: usize) -> String {
        let text = self.text(entries, key, most);
        if text.is_empty() && value(entries, key).is_none_or(is_text) {
            self.wrong(node, format!("`{key}` is missing."));
        }
        text
    }

    /// A list, or one text with commas.
    fn names(&mut self, entries: &[(Key, Node)], key: &str) -> Vec<String> {
        let Some(node) = value(entries, key) else {
            return Vec::new();
        };
        let nodes = match &node.content {
            Content::List(nodes) => nodes.as_slice(),
            _ => std::slice::from_ref(node),
        };
        let mut names: Vec<String> = Vec::new();
        for node in nodes {
            let Content::Scalar(scalar) = &node.content else {
                self.wrong(node, format!("`{key}` must be a list of names."));
                return Vec::new();
            };
            for name in scalar.text.split(',').map(str::trim) {
                if !name.is_empty() && !names.iter().any(|known| known == name) {
                    names.push(name.to_owned());
                }
            }
        }
        names
    }
}

fn is_null(node: &Node) -> bool {
    matches!(&node.content, Content::Scalar(s) if matches!(s.value, Value::Null))
}

fn is_text(node: &Node) -> bool {
    matches!(node.content, Content::Scalar(_))
}

/// The value of a key, unless it's empty.
fn value<'n>(entries: &'n [(Key, Node)], key: &str) -> Option<&'n Node> {
    let (_, node) = entries.iter().find(|(known, _)| known.name == key)?;
    Some(node).filter(|node| !is_null(node))
}

/// Reads YAML whose first line is the one after `before`. If that fails,
/// the mistakes say why.
fn read_yaml<'a>(
    file: &'a str,
    text: &str,
    before: usize,
) -> Result<(Node, Reading<'a>), Vec<Mistake>> {
    let mut reading = Reading {
        file,
        before,
        mistakes: Vec::new(),
    };
    match yaml::read(text) {
        Ok(node) => Ok((node, reading)),
        Err(problems) => {
            for problem in problems.iter().take(1) {
                reading.report(
                    problem.at.line,
                    format!("Not valid YAML: {}.", problem.message),
                    true,
                );
            }
            Err(reading.mistakes)
        }
    }
}

/// The part between the first two `---` lines, and what follows.
fn split(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().filter(|line| line.trim_end() == "---")?;
    let (start, mut end) = (first.len(), first.len());
    for line in lines {
        if line.trim_end() == "---" {
            return Some((&text[start..end], &text[end + line.len()..]));
        }
        end += line.len();
    }
    None
}

/// Reads a template. Without one, the mistakes say why.
#[must_use]
pub fn template(file: &str, id: &str, text: &str) -> (Option<IssueTemplate>, Vec<Mistake>) {
    let Some((head, body)) = split(text) else {
        let message = "The file must begin with its keys, such as `name: Bug`, between two \
                       `---` lines.";
        let mistake = Mistake {
            file: file.to_owned(),
            line: Some(1),
            message: message.to_owned(),
            is_fatal: true,
        };
        return (None, vec![mistake]);
    };
    let (node, mut reading) = match read_yaml(file, head, 1) {
        Ok(read) => read,
        Err(mistakes) => return (None, mistakes),
    };
    let known = ["name", "about", "title", "labels", "assignees"];
    let entries = reading.entries(&node, &known);
    let found = IssueTemplate {
        id: id.to_owned(),
        name: reading.required(&node, entries, "name", NAME),
        about: reading.text(entries, "about", ABOUT),
        title: reading.text(entries, "title", crate::issues::MAX_TITLE),
        labels: reading.names(entries, "labels"),
        assignees: reading.names(entries, "assignees"),
        body: body.trim_start_matches(['\r', '\n']).to_owned(),
    };
    let is_usable = !reading.mistakes.iter().any(|mistake| mistake.is_fatal);
    (is_usable.then_some(found), reading.mistakes)
}

/// Where a link of the configuration leads; nothing if it could lead
/// anywhere else than it seems to.
fn target(url: &str) -> Option<LinkTo> {
    let lower = url.to_ascii_lowercase();
    if ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| lower.len() > scheme.len() && lower.starts_with(scheme))
    {
        return Some(LinkTo::Address(url.to_owned()));
    }
    let is_part = |part: &str| !matches!(part, "" | "." | "..");
    let is_path = !url.contains([':', '\\', '?', '#']) && url.split('/').all(is_part);
    is_path.then(|| LinkTo::File(url.to_owned()))
}

/// Reads `config.yml`. With a mistake that makes a part unusable, only that
/// part is left out.
#[must_use]
pub fn config(file: &str, text: &str) -> (IssueConfig, Vec<Mistake>) {
    let mut found = IssueConfig::default();
    let says_nothing = |line: &str| line.trim().is_empty() || line.trim().starts_with('#');
    if text.lines().all(says_nothing) {
        return (found, Vec::new());
    }
    let (node, mut reading) = match read_yaml(file, text, 0) {
        Ok(read) => read,
        Err(mistakes) => return (found, mistakes),
    };
    let entries = reading.entries(&node, &["blank_issues_enabled", "contact_links"]);
    if let Some(node) = value(entries, "blank_issues_enabled") {
        match &node.content {
            Content::Scalar(s) if matches!(s.value, Value::Bool(_)) => {
                found.allows_blank = matches!(s.value, Value::Bool(true));
            }
            _ => reading.wrong(
                node,
                "`blank_issues_enabled` must be `true` or `false`.".to_owned(),
            ),
        }
    }
    let links = match value(entries, "contact_links").map(|node| (node, &node.content)) {
        None => &[],
        Some((_, Content::List(links))) => links.as_slice(),
        Some((node, _)) => {
            reading.wrong(node, "`contact_links` must be a list.".to_owned());
            &[]
        }
    };
    for link in links {
        let before = reading.mistakes.len();
        let entries = reading.entries(link, &["name", "url", "about"]);
        let name = reading.required(link, entries, "name", NAME);
        let url = reading.required(link, entries, "url", 2000);
        let about = reading.text(entries, "about", ABOUT);
        let to = target(&url);
        if to.is_none() && !url.is_empty() {
            let message = "`url` must be an address with `https:`, `http:`, or `mailto:`, or the \
                           path of a file in this repository.";
            reading.wrong(link, message.to_owned());
        }
        let is_usable = !reading.mistakes[before..].iter().any(|m| m.is_fatal);
        if let Some(to) = to.filter(|_| is_usable) {
            found.links.push(ContactLink { name, about, to });
        }
    }
    (found, reading.mistakes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The messages with their lines, `!` before fatal ones.
    fn told(mistakes: &[Mistake]) -> Vec<String> {
        let told = |m: &Mistake| {
            let mark = if m.is_fatal { "!" } else { "" };
            format!("{mark}{}: {}", m.line.unwrap_or_default(), m.message)
        };
        mistakes.iter().map(told).collect()
    }

    #[test]
    fn a_template_from_github_works_as_it_is() {
        let text = "---\nname: Bug report\nabout: Something doesn't work\ntitle: '[Bug] '\n\
                    labels: bug, needs triage, bug\nassignees: ''\n\n---\n\n**What happened?**\n";
        let (found, mistakes) = template("f", "bug", text);
        assert_eq!(told(&mistakes), Vec::<String>::new());
        let expected = IssueTemplate {
            id: "bug".into(),
            name: "Bug report".into(),
            about: "Something doesn't work".into(),
            title: "[Bug]".into(),
            labels: vec!["bug".into(), "needs triage".into()],
            assignees: vec![],
            body: "**What happened?**\n".into(),
        };
        assert_eq!(found, Some(expected));
        // With the line ends of Windows, a mark at the start, and lists.
        let text = "\u{feff}---\r\nname: Idea\r\nlabels:\r\n  - idea\r\n  - later\r\n---\r\nText";
        let (found, mistakes) = template("f", "idea", text);
        let found = found.unwrap();
        assert_eq!(
            (found.body.as_str(), found.labels.len(), mistakes.len()),
            ("Text", 2, 0)
        );
    }

    #[test]
    fn mistakes_have_a_line_and_a_reason() {
        let of = |text: &str| {
            let (found, mistakes) = template("f", "x", text);
            (found.is_some(), told(&mistakes))
        };
        let begins =
            "!1: The file must begin with its keys, such as `name: Bug`, between two `---` lines.";
        assert_eq!(of("# Bug\n"), (false, vec![begins.into()]));
        assert_eq!(of("---\nname: Bug\n"), (false, vec![begins.into()]));
        assert_eq!(
            of("---\nabout: x\ntype: bug\n---\n"),
            (
                false,
                vec![
                    "3: `type` has no effect here.".into(),
                    "!2: `name` is missing.".into()
                ]
            )
        );
        assert_eq!(
            of("---\nname: Bug\ntype: bug\n---\n"),
            (true, vec!["3: `type` has no effect here.".into()])
        );
        assert_eq!(
            of("---\nname: [a]\nlabels: [{a: b}]\n---\n"),
            (
                false,
                vec![
                    "!2: `name` must be a text.".into(),
                    "!3: `labels` must be a list of names.".into()
                ]
            )
        );
        let (is_used, told) = of("---\nname: \"Bug\nx: 'y\n---\n");
        assert!(
            !is_used && told.len() == 1 && told[0].contains("Not valid YAML"),
            "{told:?}"
        );
        let long = format!("---\nname: {}\n---\n", "n".repeat(101));
        assert_eq!(
            of(&long),
            (
                false,
                vec!["!2: `name` has more than 100 characters.".into()]
            )
        );
    }

    #[test]
    fn a_mistake_in_the_configuration_costs_only_its_part() {
        let text = "blank_issues_enabled: false\ncontact_links:\n\
                    \x20 - name: Security\n    url: docs/SECURITY.md\n    about: Report it privately\n\
                    \x20 - name: Chat\n    url: https://chat.example/room\n\
                    \x20 - name: Script\n    url: 'javascript:alert(1)'\n\
                    \x20 - name: Up\n    url: ../../admin\n\
                    \x20 - url: https://example.org/\n";
        let (found, mistakes) = config("c", text);
        assert!(!found.allows_blank);
        let to: Vec<_> = found.links.iter().map(|link| link.to.clone()).collect();
        assert_eq!(
            to,
            [
                LinkTo::File("docs/SECURITY.md".into()),
                LinkTo::Address("https://chat.example/room".into())
            ]
        );
        let lines: Vec<_> = mistakes.iter().map(|m| m.line.unwrap()).collect();
        assert_eq!(lines, [8, 10, 12], "{mistakes:?}");
        let (found, mistakes) = config("c", "blank_issues_enabled: maybe\n");
        assert!(found.allows_blank && mistakes.len() == 1);
        for nothing in ["", "# blank_issues_enabled: false\n\n"] {
            assert_eq!(config("c", nothing), (IssueConfig::default(), vec![]));
        }
    }
}
