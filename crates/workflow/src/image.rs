// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! Names of container images.

/// What Podman reads as the way to an image if a colon follows. Most of
/// them lead to files of the machine.
const TRANSPORTS: [&str; 11] = [
    "atomic",
    "containers-storage",
    "dir",
    "docker",
    "docker-archive",
    "docker-daemon",
    "oci",
    "oci-archive",
    "ostree",
    "sif",
    "tarball",
];

/// The whole name of an image, with its registry: `docker.io/library/debian:13`
/// for `debian:13`. Nothing if it isn't the name of an image.
///
/// The runner passes names to the container engine, where anything else
/// could be an option or a path on the machine.
#[must_use]
pub fn full_name(name: &str) -> Option<String> {
    let (rest, digest) = match name.split_once('@') {
        Some((rest, digest)) => (rest, Some(digest)),
        None => (name, None),
    };
    if name.len() > 512 || !digest.is_none_or(is_digest) {
        return None;
    }
    // As the engines do it: without a dot or a port, it's a directory.
    let (registry, path) = match rest.split_once('/') {
        Some((first, path)) if first.contains(['.', ':']) || first == "localhost" => {
            (Some(first), path)
        }
        _ => (None, rest),
    };
    let (path, tag) = match path.split_once(':') {
        Some((path, tag)) => (path, Some(tag)),
        None => (path, None),
    };
    let is_name =
        registry.is_none_or(is_registry) && path.split('/').all(is_part) && tag.is_none_or(is_tag);
    is_name.then(|| match registry {
        Some(_) => name.to_owned(),
        None if path.contains('/') => format!("docker.io/{name}"),
        None => format!("docker.io/library/{name}"),
    })
}

fn is_registry(registry: &str) -> bool {
    let (host, port) = match registry.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (registry, None),
    };
    let is_label = |label: &str| {
        let is_inner = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(is_inner)
    };
    let is_port = |port: &str| {
        port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
    };
    host.split('.').all(is_label) && !TRANSPORTS.contains(&host) && port.is_none_or(is_port)
}

/// Lowercase letters and digits, with `.`, `_`, `__`, or hyphens between
/// them.
fn is_part(part: &str) -> bool {
    let is_plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let ends = [part.bytes().next(), part.bytes().last()];
    let between = part.split(|c: char| c.is_ascii() && is_plain(c as u8));
    ends.into_iter().all(|end| end.is_some_and(is_plain))
        && between.into_iter().all(|separator| {
            matches!(separator, "" | "." | "_" | "__") || separator.bytes().all(|b| b == b'-')
        })
}

fn is_tag(tag: &str) -> bool {
    let is_inner = |b: u8| b.is_ascii_alphanumeric() || b"_.-".contains(&b);
    (1..=128).contains(&tag.len()) && !tag.starts_with(['.', '-']) && tag.bytes().all(is_inner)
}

fn is_digest(digest: &str) -> bool {
    digest.split_once(':').is_some_and(|(algorithm, hash)| {
        let length = match algorithm {
            "sha256" => 64,
            "sha512" => 128,
            _ => return false,
        };
        let is_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        hash.len() == length && hash.bytes().all(is_hex)
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn conf_ci_05_containers_an_image_has_a_whole_name() {
        let digest = format!("ghcr.io/o/i:1@sha256:{}", "0a".repeat(32));
        for (name, full) in [
            ("debian", "docker.io/library/debian"),
            ("debian:13", "docker.io/library/debian:13"),
            ("docker:27-dind", "docker.io/library/docker:27-dind"),
            // Without its registry, Podman would look for a file.
            ("dir:a", "docker.io/library/dir:a"),
            ("owner/image:V_1.0-a", "docker.io/owner/image:V_1.0-a"),
            ("a/b/c", "docker.io/a/b/c"),
            ("quay.io/a/b__c.d--e", "quay.io/a/b__c.d--e"),
            ("localhost/a", "localhost/a"),
            ("localhost:5000/a_b/c-d:1.2", "localhost:5000/a_b/c-d:1.2"),
            ("registry:5000/a", "registry:5000/a"),
            (digest.as_str(), digest.as_str()),
        ] {
            assert_eq!(full_name(name).as_deref(), Some(full), "{name}");
        }
    }

    #[test]
    fn conf_ci_05_containers_an_image_is_no_option_and_no_path() {
        let short = format!("a@sha256:{}", "0".repeat(63));
        let long = "a".repeat(513);
        for name in [
            "",
            "--privileged",
            "-v",
            "a b",
            "a\nb",
            "ä",
            "/a",
            "a//b",
            "a/",
            "../a",
            "a/../b",
            "Debian",
            "a_-b",
            "a___b",
            "a:",
            "a:-1",
            "a:b:c",
            "a@b",
            "a@sha256:0",
            "a@md5:00000000000000000000000000000000",
            short.as_str(),
            long.as_str(),
            "docker://debian",
            "dir:/etc",
            "dir:etc/a",
            "dir:5000/a",
            "oci:5000/a",
            "oci-archive:/a.tar",
            "docker-daemon:a:b",
            "-a.b/c",
            "a.b:0/c",
            "a.b:+1/c",
            "a.b:65536/c",
        ] {
            assert_eq!(full_name(name), None, "{name}");
        }
    }

    proptest! {
        /// The first colon of a whole name comes after a registry or the
        /// path in it, so Podman can't take what's before it for something
        /// else, and the whole name of a whole name is the same.
        #[test]
        fn a_whole_name_is_never_a_way_to_a_file(name in "[a-z./:@-]{1,24}|(dir|oci|docker|sif):[a-z0-9/:.]{0,16}") {
            if let Some(full) = full_name(&name) {
                let first = full.split(':').next().unwrap_or_default();
                prop_assert!(!TRANSPORTS.contains(&first), "{}", full);
                prop_assert!(!full.starts_with(['-', '/', '.']), "{}", full);
                prop_assert_eq!(full_name(&full), Some(full));
            }
        }
    }
}
