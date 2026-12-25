// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Asking another server what its tags and branches point to, for the
//! person at the command line who named that server. Nothing is fetched.

use crate::error::GitError;
use crate::object::ObjectId;
use crate::runner::Runner;

/// The commit of a tag or, if there's no such tag, a branch. The URL is
/// `https://…`, or `http://…` if the caller allows it; Git asks for no
/// password and doesn't follow redirects to other servers.
pub async fn commit_of(
    runner: &Runner,
    url: &str,
    version: &str,
) -> Result<Option<ObjectId>, GitError> {
    let mut command = runner
        .global()
        .config("protocol.https.allow", "always")
        .config("http.followRedirects", "false")
        .config("credential.helper", "")
        .config("core.askPass", "");
    if url.starts_with("http://") {
        command = command.config("protocol.http.allow", "always");
    } else if !url.starts_with("https://") {
        return Err(GitError::InvalidArgument("the URL isn't http(s)"));
    }
    let tag = format!("refs/tags/{version}");
    // What an annotated tag points to.
    let peeled = format!("{tag}^{{}}");
    let names = [peeled, tag, format!("refs/heads/{version}")];
    let out = command
        .args(["ls-remote", "--quiet", "--end-of-options", url])
        .args(&names)
        .run()
        .await?;
    // The names are patterns to Git, which may match others too.
    let listed: Vec<_> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect();
    for name in &names {
        if let Some((id, _)) = listed.iter().find(|(_, listed)| listed == name) {
            let id = ObjectId::parse(id).map_err(GitError::Protocol)?;
            return Ok(Some(id));
        }
    }
    Ok(None)
}
