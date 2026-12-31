// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: Apache-2.0
//! The runner's calls to the server. It always connects by itself, so its
//! machine needs no open port.

use std::io::Read;
use std::time::Duration;

use serde::Serialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use slath_runner_protocol::report::{Answer, Report};
use slath_runner_protocol::version::{CURRENT, HEADER, Mismatch, Side, check};
use slath_runner_protocol::{
    About, Artifact, Artifacts, Cache, Checks, Find, FindActions, Found, FoundAction, FoundActions,
    NextTask, Offer, Register, Registered, Save, Saved, Secret, Task, Upload, this_machine,
};
use ureq::http::Response;
use ureq::tls::{Certificate, PemItem, RootCerts, TlsConfig, parse_pem};
use ureq::{Agent, Body, RequestBuilder, SendBody};

/// The server holds a request for a job up to 30 s.
const WAIT: Duration = Duration::from_secs(75);
const CONNECT: Duration = Duration::from_secs(15);

/// How long nothing may move while an artifact is on its way. A proxy may
/// pass it on only once it has everything.
const STILL: Duration = Duration::from_secs(5 * 60);

/// More than a task with all its secrets and contexts.
const MOST: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Server {
    agent: Agent,
    url: String,
    credential: Option<Secret>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the address of the server {0}")]
    Address(&'static str),
    #[error("the certificates in `ca_file` can't be read: {0}")]
    Certificates(String),
    /// It may work again later.
    #[error("the server can't be reached: {0}")]
    Unreachable(String),
    /// The server doesn't know the credential, or not anymore.
    #[error("{0}")]
    NotKnown(String),
    #[error("{0}")]
    Version(#[from] Mismatch),
    #[error("{0}")]
    Refused(String),
}

impl Error {
    /// Whether it's worth trying again.
    pub fn may_pass(&self) -> bool {
        matches!(self, Self::Unreachable(_))
    }
}

impl Server {
    /// `ca` has certificates in PEM that are trusted instead of the usual
    /// ones, for a server with one of its own.
    pub fn new(url: &str, ca: Option<&[u8]>) -> Result<Self, Error> {
        let mut tls = TlsConfig::builder();
        if let Some(pem) = ca {
            let mut certificates: Vec<Certificate<'static>> = Vec::new();
            for item in parse_pem(pem) {
                match item {
                    Ok(PemItem::Certificate(certificate)) => certificates.push(certificate),
                    Ok(_) => {}
                    Err(e) => return Err(Error::Certificates(e.to_string())),
                }
            }
            if certificates.is_empty() {
                return Err(Error::Certificates("there are none".to_owned()));
            }
            tls = tls.root_certs(RootCerts::new_with_certs(&certificates));
        }
        let agent = Agent::config_builder()
            // The credential must not go anywhere else.
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(WAIT))
            .timeout_connect(Some(CONNECT))
            .user_agent(concat!("slath-runner/", env!("CARGO_PKG_VERSION")))
            .tls_config(tls.build())
            .build()
            .new_agent();
        Ok(Self {
            agent,
            url: address(url)?,
            credential: None,
        })
    }

    #[must_use]
    pub fn with_credential(mut self, credential: Secret) -> Self {
        self.credential = Some(credential);
        self
    }

    pub fn register(&self, request: &Register) -> Result<Registered, Error> {
        self.call("register", request)
    }

    /// Tells how this machine is set up.
    pub fn introduce(&self, about: &About) -> Result<(), Error> {
        self.call("about", about).map(|_: IgnoredAny| ())
    }

    /// Tells what `slath-runner doctor` has found.
    pub fn tell_checks(&self, checks: &Checks) -> Result<(), Error> {
        self.call("checks", checks).map(|_: IgnoredAny| ())
    }

    /// Asks for a job, and waits a while if there's none.
    pub fn next_task(&self, free: u32) -> Result<Option<Task>, Error> {
        Ok(self.ask(free)?.task)
    }

    fn ask(&self, free: u32) -> Result<Offer, Error> {
        let request = NextTask {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            free,
            machine: this_machine(),
        };
        self.call("tasks/next", &request)
    }

    /// Whether the server knows this runner. Without a free place, it gives
    /// no job and answers at once: whether it's on the same machine.
    pub fn check(&self) -> Result<bool, Error> {
        Ok(self.ask(0)?.is_next_to_server)
    }

    pub fn report(&self, task: &str, report: &Report) -> Result<Answer, Error> {
        self.call(&format!("tasks/{task}/report"), report)
    }

    /// Keeps a file, or several in an archive, for the run of a task.
    pub fn upload(
        &self,
        task: &str,
        upload: &Upload,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<Artifact, Error> {
        let (overwrite, days) = (upload.overwrite.to_string(), upload.days);
        let days = days.map(|days| days.to_string());
        let about = [
            ("name", Some(&upload.name)),
            ("sha256", Some(&upload.sha256)),
            ("overwrite", Some(&overwrite)),
            ("file", upload.file.as_ref()),
            ("days", days.as_ref()),
        ];
        let about = about.into_iter();
        let about = about.filter_map(|(name, value)| Some((name, value?.as_str())));
        self.send_file(&format!("tasks/{task}/artifacts"), about, size, content)
    }

    /// What the jobs of a task's run have kept so far.
    pub fn artifacts(&self, task: &str) -> Result<Vec<Artifact>, Error> {
        let request = self
            .agent
            .get(self.address(&format!("tasks/{task}/artifacts")));
        let found: Artifacts = read_answer(self.known(request).call())?;
        Ok(found.artifacts)
    }

    pub fn download(&self, task: &str, artifact: &str) -> Result<impl Read + use<>, Error> {
        self.fetch_file(&format!("tasks/{task}/artifacts/{artifact}"))
    }

    /// Where the actions are that a task names, in the same order.
    pub fn find_actions(&self, task: &str, find: &FindActions) -> Result<Vec<FoundAction>, Error> {
        let found: FoundActions = self.call(&format!("tasks/{task}/actions/find"), find)?;
        Ok(found.actions)
    }

    /// The best entry of the caches that a task can read.
    pub fn find_cache(&self, task: &str, find: &Find) -> Result<Option<Cache>, Error> {
        let found: Found = self.call(&format!("tasks/{task}/caches/find"), find)?;
        Ok(found.cache)
    }

    /// Keeps an entry for later runs. Returns whether it's a new one.
    pub fn save_cache(
        &self,
        task: &str,
        save: &Save,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<bool, Error> {
        let about = [
            ("key", &*save.key),
            ("version", &*save.version),
            ("sha256", &*save.sha256),
        ];
        let path = format!("tasks/{task}/caches");
        let saved: Saved = self.send_file(&path, about, size, content)?;
        Ok(saved.is_new)
    }

    pub fn cache(&self, task: &str, cache: &str) -> Result<impl Read + use<>, Error> {
        self.fetch_file(&format!("tasks/{task}/caches/{cache}"))
    }

    fn send_file<'a, T: DeserializeOwned>(
        &self,
        path: &str,
        about: impl IntoIterator<Item = (&'a str, &'a str)>,
        size: u64,
        content: &mut dyn Read,
    ) -> Result<T, Error> {
        let request = self
            .agent
            .post(self.address(path))
            .query_pairs(about)
            .content_type("application/octet-stream")
            .header("content-length", size.to_string())
            // The server says no before it has all of it.
            .header("expect", "100-continue");
        read_answer(self.moving(request).send(SendBody::from_reader(content)))
    }

    fn fetch_file(&self, path: &str) -> Result<impl Read + use<>, Error> {
        let answer = self.moving(self.agent.get(self.address(path))).call();
        let answer = answer.map_err(|e| Error::Unreachable(e.to_string()))?;
        if !answer.status().is_success() {
            return Err(read_answer::<serde_json::Value>(Ok(answer))
                .err()
                .unwrap_or_else(|| Error::Refused("the server sends nothing".to_owned())));
        }
        Ok(answer.into_body().into_reader())
    }

    fn address(&self, path: &str) -> String {
        format!("{}/api/runner/v1/{path}", self.url)
    }

    /// A request that says who asks.
    fn known<B>(&self, request: RequestBuilder<B>) -> RequestBuilder<B> {
        let request = request.header(HEADER, CURRENT.to_string());
        match &self.credential {
            Some(credential) => {
                request.header("authorization", format!("Bearer {}", credential.expose()))
            }
            None => request,
        }
    }

    /// The same for one that takes as long as there's something to move.
    fn moving<B>(&self, request: RequestBuilder<B>) -> RequestBuilder<B> {
        let request = request
            .config()
            .timeout_global(None)
            .timeout_per_read(Some(STILL))
            .timeout_per_write(Some(STILL))
            .build();
        self.known(request)
    }

    fn call<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T, Error> {
        let request = self
            .agent
            .post(self.address(path))
            .content_type("application/json");
        let body = serde_json::to_vec(body).map_err(|e| Error::Refused(e.to_string()))?;
        read_answer(self.known(request).send(&body[..]))
    }
}

fn read_answer<T: DeserializeOwned>(
    answer: Result<Response<Body>, ureq::Error>,
) -> Result<T, Error> {
    // The error names the host, never the headers.
    let mut answer = answer.map_err(|e| Error::Unreachable(e.to_string()))?;
    let text = answer.body_mut().with_config().limit(MOST).read_to_string();
    let text = text.map_err(|e| Error::Unreachable(e.to_string()))?;
    read(&answer, &text)
}

fn read<T: DeserializeOwned>(answer: &Response<Body>, text: &str) -> Result<T, Error> {
    let status = answer.status();
    // A proxy in between may say this, without the server's header.
    if status.is_server_error() || status.as_u16() == 429 {
        return Err(Error::Unreachable(format!("it answers {status}")));
    }
    let version = answer.headers().get(HEADER);
    check(version.and_then(|v| v.to_str().ok()), Side::Server)?;
    if status.is_success() {
        let parsed = serde_json::from_str(text);
        return parsed.map_err(|e| Error::Refused(format!("the server's answer is wrong: {e}")));
    }
    let problem: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let first = &problem["errors"][0]["message"];
    let detail = [first, &problem["detail"], &problem["title"]];
    let detail = detail.into_iter().find_map(|text| text.as_str());
    let why = detail.map_or_else(|| format!("the server answers {status}"), str::to_owned);
    Err(if status.as_u16() == 401 {
        Error::NotKnown(why)
    } else {
        Error::Refused(why)
    })
}

/// The address without a slash at the end. Without TLS, anybody on the way
/// could read secrets and change what runs here, so that's only for a
/// server on the same machine.
fn address(url: &str) -> Result<String, Error> {
    let url = url.trim_end_matches('/');
    let uri: ureq::http::Uri = url.parse().map_err(|_| Error::Address("isn't valid"))?;
    let host = uri.host().unwrap_or_default();
    let is_here = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    match uri.scheme_str() {
        _ if host.is_empty() || uri.query().is_some() || url.contains(['@', '#']) => {
            Err(Error::Address("must look like `https://git.example.org`"))
        }
        Some("https") => Ok(url.to_owned()),
        Some("http") if is_here => Ok(url.to_owned()),
        _ => Err(Error::Address("must start with `https://`")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn conf_ci_02_secrets_only_go_over_tls() {
        for good in [
            "https://git.example.org",
            "https://git.example.org:8443/slath/",
            "http://localhost:3000",
            "http://127.0.0.1",
            "http://[::1]:3000",
        ] {
            assert_eq!(address(good).unwrap(), good.trim_end_matches('/'));
        }
        for bad in [
            "",
            "git.example.org",
            "http://git.example.org",
            "http://localhost.example.org",
            "ftp://a.org",
            "https://",
            "https://a.org?b",
            "https://user@a.org",
            "http://localhost@a.org",
        ] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn certificates_must_be_some() {
        let error = Server::new("https://a.org", Some(b"")).unwrap_err();
        assert!(error.to_string().contains("there are none"), "{error}");
        assert!(Server::new("https://a.org", None).is_ok());
    }
}
