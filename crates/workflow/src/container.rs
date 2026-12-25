// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The containers of a job.
//!
//! A workflow can't pass options to the container engine: with them a job
//! could reach the machine it runs on.

use std::time::Duration;

use crate::reader::{Reader, Values, count};
use crate::schema::{CONTAINER, SERVICE};
use crate::trigger::is_name;
use crate::yaml::Node;
use crate::{Template, scopes};

/// What the steps of a job run in.
#[derive(Debug, Clone)]
pub struct Container {
    pub image: Template,
    pub env: Values,
}

/// A container that runs beside a job, such as a database.
#[derive(Debug, Clone)]
pub struct Service {
    pub image: Template,
    pub env: Values,
    pub ports: Vec<Port>,
    pub health: Option<Health>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Port {
    /// Where the job finds it, at `localhost`; any free port if missing.
    pub published: Option<u16>,
    pub inside: u16,
    pub udp: bool,
}

/// How to tell that a service is ready.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Health {
    pub command: String,
    pub interval: Option<Duration>,
    pub timeout: Option<Duration>,
    pub start_period: Option<Duration>,
    pub retries: Option<u32>,
}

impl Container {
    pub(crate) fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
        if node.scalar().is_some() {
            return Some(Self {
                image: read_image(node, reader)?,
                env: Vec::new(),
            });
        }
        let fields = reader.fields(node, &CONTAINER);
        let Some(image) = fields.get("image") else {
            reader.error(node.at, "`container` needs `image`");
            return None;
        };
        Some(Self {
            image: read_image(image, reader)?,
            env: fields.get("env").map_or_else(Vec::new, |node| {
                reader.values(node, "`env`", scopes::JOB_ENV)
            }),
        })
    }
}

impl Service {
    pub(crate) fn read_all(node: &Node, reader: &mut Reader) -> Vec<(String, Self)> {
        let mut services = Vec::new();
        for (key, node) in reader.entries(node, "`services`") {
            if !is_name(&key.name) {
                let message = format!("`{}` can't be the name of a service", key.name);
                reader.error(key.at, message);
            }
            let service = Self::read(node, reader);
            services.extend(service.map(|service| (key.name.clone(), service)));
        }
        services
    }

    fn read(node: &Node, reader: &mut Reader) -> Option<Self> {
        let fields = reader.fields(node, &SERVICE);
        let Some(image) = fields.get("image") else {
            reader.error(node.at, "a service needs `image`");
            return None;
        };
        let mut ports = Vec::new();
        if let Some(node) = fields.get("ports") {
            for node in reader.list(node, "`ports`") {
                let Some(text) = reader.text(node, "a port") else {
                    continue;
                };
                match Port::parse(text) {
                    Some(port) => ports.push(port),
                    None => {
                        let message = format!("`{text}` isn't a port; use `5432` or `5432:5432`");
                        reader.error(node.at, message);
                    }
                }
            }
        }
        let health = fields.get("options").and_then(|node| {
            let options = reader.text(node, "`options`")?;
            Health::parse(options)
                .map_err(|problem| reader.error(node.at, problem))
                .ok()
        });
        Some(Self {
            image: read_image(image, reader)?,
            env: fields.get("env").map_or_else(Vec::new, |node| {
                reader.values(node, "`env`", scopes::JOB_ENV)
            }),
            ports,
            health,
        })
    }
}

fn read_image(node: &Node, reader: &mut Reader) -> Option<Template> {
    let image = reader.template(node, "the image", scopes::JOB)?;
    if let Some(name) = image.fixed()
        && !is_image(name)
    {
        reader.error(node.at, not_an_image(name));
    }
    Some(image)
}

/// Whether it looks like the name of an image. The runner passes it to the
/// container engine, where anything else could be taken for an option.
pub(crate) fn is_image(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/@".contains(&b))
        && name.split('/').all(|part| !part.is_empty())
}

pub(crate) fn not_an_image(name: &str) -> String {
    format!("`{name}` isn't the name of an image, such as `debian:13` or `ghcr.io/owner/image:1`")
}

impl Port {
    fn parse(text: &str) -> Option<Self> {
        let (ports, udp) = match text.split_once('/') {
            Some((ports, "udp")) => (ports, true),
            Some((ports, "tcp")) => (ports, false),
            Some(_) => return None,
            None => (text, false),
        };
        let port = |text: &str| text.parse().ok().filter(|port| *port != 0);
        Some(match ports.split_once(':') {
            Some((published, inside)) => Self {
                published: Some(port(published)?),
                inside: port(inside)?,
                udp,
            },
            None => Self {
                published: None,
                inside: port(ports)?,
                udp,
            },
        })
    }
}

impl Health {
    /// Reads the options of `docker create` that describe a health check.
    fn parse(options: &str) -> Result<Self, String> {
        let mut health = Self::default();
        let mut words = words(options)?.into_iter();
        while let Some(word) = words.next() {
            let (name, value) = match word.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (word, None),
            };
            if !SERVICE_OPTIONS.contains(&name.as_str()) {
                return Err(format!(
                    "`{name}` isn't supported; `options` knows only {}",
                    SERVICE_OPTIONS.join(", ")
                ));
            }
            let value = value
                .or_else(|| words.next())
                .ok_or_else(|| format!("`{name}` needs a value"))?;
            let invalid = || format!("`{value}` isn't a valid value for `{name}`");
            let time = || duration(&value).map(Some).ok_or_else(invalid);
            match name.as_str() {
                "--health-interval" => health.interval = time()?,
                "--health-timeout" => health.timeout = time()?,
                "--health-start-period" => health.start_period = time()?,
                "--health-retries" => {
                    let retries = value.parse().ok().and_then(count);
                    health.retries = Some(retries.ok_or_else(invalid)?);
                }
                _ => health.command = value,
            }
        }
        if health.command.is_empty() {
            return Err("a health check needs `--health-cmd`".into());
        }
        Ok(health)
    }
}

const SERVICE_OPTIONS: [&str; 5] = [
    "--health-cmd",
    "--health-interval",
    "--health-timeout",
    "--health-retries",
    "--health-start-period",
];

/// Splits a line at its spaces; quotes keep spaces together.
fn words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next() {
                        Some(end) if end == c => break,
                        Some('\\') if c == '"' => word.extend(chars.next()),
                        Some(inside) => word.push(inside),
                        None => return Err(format!("`options` has no closing {c}")),
                    }
                }
            }
            '\\' => word.get_or_insert_default().extend(chars.next()),
            c if c.is_whitespace() => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

/// `10s`, `1m30s`, or `500ms`.
fn duration(text: &str) -> Option<Duration> {
    let mut total = Duration::ZERO;
    let mut rest = text;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        let number: u32 = rest[..digits].parse().ok()?;
        let unit_and_rest = &rest[digits..];
        let end = unit_and_rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(unit_and_rest.len());
        let unit = match &unit_and_rest[..end] {
            "ms" => Duration::from_millis(1),
            "s" => Duration::from_secs(1),
            "m" => Duration::from_secs(60),
            "h" => Duration::from_secs(3600),
            _ => return None,
        };
        total = total.checked_add(unit.checked_mul(number)?)?;
        rest = &unit_and_rest[end..];
    }
    (!total.is_zero()).then_some(total)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_health_check_is_read_from_the_usual_options() {
        let options = "--health-cmd \"pg_isready -U 'a b'\" --health-interval=1m30s\n\
                       --health-timeout 500ms --health-retries 5";
        let health = Health::parse(options).unwrap();
        assert_eq!(health.command, "pg_isready -U 'a b'");
        assert_eq!(health.interval, Some(Duration::from_secs(90)));
        assert_eq!(health.timeout, Some(Duration::from_millis(500)));
        assert_eq!(health.retries, Some(5));
        assert_eq!(health.start_period, None);
    }

    #[test]
    fn conf_ci_05_containers_other_options_are_refused() {
        for (options, problem) in [
            ("--privileged", "`--privileged` isn't supported"),
            ("--health-cmd x -v /:/host", "`-v` isn't supported"),
            (
                "--health-cmd=x --network=host",
                "`--network` isn't supported",
            ),
            ("--health-cmd", "needs a value"),
            ("--health-retries 3", "needs `--health-cmd`"),
            ("--health-cmd x --health-retries 0", "isn't a valid value"),
            ("--health-cmd x --health-interval 5", "isn't a valid value"),
            ("--health-cmd 'x", "no closing"),
        ] {
            let error = Health::parse(options).unwrap_err();
            assert!(error.contains(problem), "{options}: {error}");
        }
    }

    #[test]
    fn conf_ci_05_containers_an_image_cannot_be_an_option() {
        for name in [
            "debian",
            "debian:13",
            "localhost:5000/a_b/c-d:1.2",
            "ghcr.io/o/i@sha256:0123456789abcdef",
        ] {
            assert!(is_image(name), "{name}");
        }
        for name in [
            "",
            "--privileged",
            "-v",
            "a b",
            "a\nb",
            "docker://debian",
            "/a",
            "ä",
        ] {
            assert!(!is_image(name), "{name}");
        }
    }

    #[test]
    fn ports_may_be_published() {
        let port = |published, inside, udp| {
            Some(Port {
                published,
                inside,
                udp,
            })
        };
        assert_eq!(Port::parse("5432"), port(None, 5432, false));
        assert_eq!(Port::parse("80:8080/tcp"), port(Some(80), 8080, false));
        assert_eq!(Port::parse("53:53/udp"), port(Some(53), 53, true));
        for text in ["0", "70000", "127.0.0.1:80:80", "80/sctp", "1-5", ""] {
            assert_eq!(Port::parse(text), None, "{text}");
        }
    }
}
