// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Attachments: files uploaded into issue and comment text.
//!
//! Uploading needs the right to comment in the repository; reading needs
//! read access to it, so a private repository's attachments look missing to
//! everyone else. An attachment's ID only works with its own repository.
//! The type is detected from the content: allowlisted images display
//! inline, everything else (SVG, HTML, PDF, text, …) is a download.
//!
//! An image loses its metadata before it is stored (see [`crate::image_meta`]):
//! what is removed is scanned with push protection's rules first, and a
//! block-rule finding refuses the upload. The pixels aren't looked at for
//! secrets. An animated image is kept but offered only as a download.

use std::collections::HashMap;

use slath_core::authz::{Action, Subject};
use slath_core::ids::UserId;
use slath_db::blobs::Attachment;

use slath_core::config::ScanMode;
use slath_core::secret_scan::Tier;

use crate::Services;
use crate::blobs::{BlobStore, BlobWriter, Staged};
use crate::error::{Result, ServiceError};
use crate::image_meta::{self, Format};
use crate::repos::RepoAccess;

/// Longest stored file name in bytes.
const MAX_FILENAME: usize = 255;

/// The content type for a file's first bytes: an image type that browsers
/// may display, or `None` for "download only".
#[must_use]
pub fn image_type(head: &[u8]) -> Option<&'static str> {
    Format::detect(head).map(Format::content_type)
}

/// A secret-looking finding in an image's metadata that doesn't refuse the
/// upload (a warn rule, or push protection set to warn). The metadata is
/// removed either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataWarning {
    pub rule: String,
    pub description: String,
    /// Where in the image: "EXIF", "PNG text chunk", ….
    pub place: &'static str,
}

/// An uploaded file, ready to be stored.
pub(crate) struct Prepared {
    pub staged: Staged,
    pub filename: String,
    pub content_type: &'static str,
    pub animated: bool,
    /// About the metadata that was removed.
    pub warnings: Vec<MetadataWarning>,
}

/// An image checked and without its metadata.
pub(crate) struct CleanImage {
    pub bytes: Vec<u8>,
    pub animated: bool,
    /// In pixels.
    pub size: (u32, u32),
    metadata: Vec<image_meta::Metadata>,
}

fn unreadable() -> ServiceError {
    ServiceError::invalid(
        "file",
        "image",
        "The image can’t be read; it may be damaged.",
    )
}

/// "40 million", or "15,000" below a million.
fn pixel_count(n: u64) -> String {
    if n >= 1_000_000 {
        return format!("{} million", n / 1_000_000);
    }
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Strips an image and decodes the result's first frame, which must have
/// the dimensions the container declares.
pub(crate) fn clean_image(data: &[u8], max_pixels: u64) -> Result<Option<CleanImage>> {
    let Some(s) = image_meta::strip(data).map_err(|_| unreadable())? else {
        return Ok(None);
    };
    if s.frame_pixels > max_pixels && s.animated {
        return Err(ServiceError::invalid(
            "file",
            "image",
            format!(
                "The animation’s frames have {} pixels together; images may have at most {}.",
                pixel_count(s.frame_pixels),
                pixel_count(max_pixels)
            ),
        ));
    }
    if u64::from(s.width) * u64::from(s.height) > max_pixels {
        return Err(ServiceError::invalid(
            "file",
            "image",
            format!(
                "The image is {}×{} pixels; images may have at most {} pixels.",
                s.width,
                s.height,
                pixel_count(max_pixels)
            ),
        ));
    }
    let format = match s.format {
        Format::Png => image::ImageFormat::Png,
        Format::Jpeg => image::ImageFormat::Jpeg,
        Format::Gif => image::ImageFormat::Gif,
        Format::WebP => image::ImageFormat::WebP,
    };
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&s.bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(s.width);
    limits.max_image_height = Some(s.height);
    limits.max_alloc = Some(max_pixels.saturating_mul(8));
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| unreadable())?;
    if (decoded.width(), decoded.height()) != (s.width, s.height) {
        return Err(unreadable());
    }
    Ok(Some(CleanImage {
        bytes: s.bytes,
        animated: s.animated,
        size: (s.width, s.height),
        metadata: s.metadata,
    }))
}

/// The name to store for an uploaded file: the last path component, with
/// control characters removed, at most 255 bytes.
#[must_use]
pub fn clean_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out = String::new();
    for c in base.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > MAX_FILENAME {
            break;
        }
        out.push(c);
    }
    let out = out.trim().trim_start_matches('.').trim().to_owned();
    if out.is_empty() {
        "file".to_owned()
    } else {
        out
    }
}

/// The URL path of an attachment.
#[must_use]
pub fn attachment_path(ns: &str, repo: &str, a: &Attachment) -> String {
    let name: String = percent_encode(&a.filename);
    format!("/{ns}/{repo}/attachments/{}/{name}", a.id)
}

/// Percent-encodes everything but unreserved characters.
#[must_use]
pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Services {
    /// Checks that the subject may upload into a repository, before any of
    /// the upload is read.
    pub async fn attachment_upload_access(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
    ) -> Result<RepoAccess> {
        let a = self
            .issues_access(subject, ns, repo, Action::CommentCreate)
            .await?;
        self.require_confirmed(subject).await?;
        Ok(a)
    }

    /// A writer for an upload of at most `attachment_max_bytes`.
    pub async fn attachment_writer(&self) -> Result<BlobWriter> {
        self.blobs
            .writer(self.config.limits.attachment_max_bytes.0)
            .await
            .map_err(ServiceError::internal)
    }

    /// Stores an uploaded file as an attachment of the repository: an
    /// image without its metadata, anything else as it is. Returns the
    /// warnings about the removed metadata.
    pub async fn create_attachment(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        filename: &str,
        staged: Staged,
    ) -> Result<(Attachment, Vec<MetadataWarning>)> {
        self.authorize(subject, a, Action::CommentCreate)?;
        let uploader = match subject {
            Subject::User { id, .. } => *id,
            _ => return Err(ServiceError::Unauthenticated),
        };
        let file = self.prepare_file(&a.repo, filename, staged).await?;
        let size = file.staged.size_i64();
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        let sha = self.store_blob(&mut tx, file.staged).await?;
        let id = slath_db::blobs::insert_attachment(
            &mut tx,
            &slath_db::blobs::NewAttachment {
                repo: a.repo.id,
                uploader,
                sha256: &sha,
                filename: &file.filename,
                content_type: file.content_type,
                size,
                animated: file.animated,
            },
        )
        .await?;
        tx.commit().await.map_err(ServiceError::internal)?;
        let att = slath_db::blobs::get_attachment(&self.pool, a.repo.id, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        Ok((att, file.warnings))
    }

    /// Checks an uploaded file, and takes the metadata out of an image.
    pub(crate) async fn prepare_file(
        &self,
        repo: &slath_db::repos::Repo,
        filename: &str,
        staged: Staged,
    ) -> Result<Prepared> {
        if staged.size == 0 {
            return Err(ServiceError::invalid("file", "empty", "The file is empty."));
        }
        let filename = clean_filename(filename);
        let mut staged = staged;
        let mut content_type = "application/octet-stream";
        let mut animated = false;
        let mut warnings = Vec::new();
        if let Some(format) = Format::detect(&staged.head) {
            let data = staged.read().await.map_err(ServiceError::internal)?;
            let max = self.config.limits.image_max_pixels;
            let img = self
                .decode_image(move || clean_image(&data, max))
                .await??
                .ok_or_else(unreadable)?;
            warnings = self.check_metadata(repo, &img.metadata).await?;
            let mut w = self
                .blobs
                .writer(img.bytes.len() as u64)
                .await
                .map_err(ServiceError::internal)?;
            w.write(&img.bytes).await.map_err(ServiceError::internal)?;
            staged = w.finish().await.map_err(ServiceError::internal)?;
            content_type = format.content_type();
            animated = img.animated;
        }
        Ok(Prepared {
            staged,
            filename,
            content_type,
            animated,
            warnings,
        })
    }

    /// Scans an image's metadata: a block-rule finding refuses the upload
    /// when push protection blocks in the repository, every other finding
    /// is a warning.
    async fn check_metadata(
        &self,
        repo: &slath_db::repos::Repo,
        metadata: &[image_meta::Metadata],
    ) -> Result<Vec<MetadataWarning>> {
        let parts: Vec<(Option<&str>, &[u8])> =
            metadata.iter().map(|m| (None, m.text.as_slice())).collect();
        let found = self.findings_in(repo, &parts, false).await?;
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let block = self.push_protection_mode(repo.id).await? == ScanMode::Block;
        if let Some((i, f)) = found.iter().find(|(_, f)| block && f.tier == Tier::Block) {
            return Err(ServiceError::invalid(
                "file",
                "secret",
                format!(
                    "The image’s metadata ({}) contains what looks like a secret ({}, rule {}). \
                     Remove it from the image and upload it again.",
                    metadata[*i].place, f.description, f.rule
                ),
            ));
        }
        let mut out: Vec<MetadataWarning> = found
            .into_iter()
            .map(|(i, f)| MetadataWarning {
                rule: f.rule,
                description: f.description,
                place: metadata[i].place,
            })
            .collect();
        out.dedup();
        Ok(out)
    }

    /// An attachment and its file (or who removed it), for a subject who
    /// can read the repository. A work order's task token doesn't find
    /// one uploaded by someone below its content trust, as it gets only a
    /// placeholder where the image is shown.
    pub async fn attachment(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        id: uuid::Uuid,
    ) -> Result<(RepoAccess, Attachment, AttachmentBytes)> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let att = slath_db::blobs::get_attachment(&self.pool, a.repo.id, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        if let Some(f) = self.content_trust_filter(subject).await? {
            let standing = match att.uploader_id {
                Some(u) => self.pusher_standing(u, &a.repo).await?,
                None => slath_core::origin::Origin::Anonymous,
            };
            if !f.level.admits(standing) {
                return Err(ServiceError::NotFound);
            }
        }
        let bytes = match (&att.blob_sha256, &att.removed) {
            (Some(sha), _) => AttachmentBytes::File(
                self.blobs
                    .open(sha)
                    .await
                    .map_err(ServiceError::internal)?
                    .ok_or_else(|| ServiceError::internal("attachment file missing"))?,
            ),
            (None, r) => AttachmentBytes::Removed {
                by: self.user_name(r.as_ref().and_then(|r| r.by)).await?,
            },
        };
        Ok((a, att, bytes))
    }

    /// An account's name, while it exists.
    pub async fn user_name(&self, id: Option<UserId>) -> Result<Option<String>> {
        Ok(match id {
            Some(id) => slath_db::users::get(&self.pool, id).await?.map(|u| u.name),
            None => None,
        })
    }

    /// Whether the subject may remove the attachment: its uploader, or a
    /// repository admin.
    #[must_use]
    pub fn may_remove_attachment(
        &self,
        subject: &Subject,
        a: &RepoAccess,
        att: &Attachment,
    ) -> bool {
        let own = matches!(subject, Subject::User { id, .. } if att.uploader_id == Some(*id));
        (own && a.can(subject, Action::AttachmentRemoveOwn))
            || a.can(subject, Action::AttachmentRemove)
    }

    /// Removes an attachment: its bytes go at once (the file too when
    /// nothing else uses it), and its row stays as a tombstone with the
    /// digest, uploader, remover, and time. Audited. Removing a removed
    /// attachment changes nothing.
    pub async fn remove_attachment(
        &self,
        subject: &Subject,
        ns: &str,
        repo: &str,
        id: uuid::Uuid,
    ) -> Result<()> {
        let a = self
            .repo_access(subject, ns, repo, Action::RepoRead)
            .await?;
        let att = slath_db::blobs::get_attachment(&self.pool, a.repo.id, id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        if !self.may_remove_attachment(subject, &a, &att) {
            self.authorize(subject, &a, Action::AttachmentRemove)?;
        }
        let Subject::User { id: by, .. } = subject else {
            return Err(ServiceError::Unauthenticated);
        };
        let Some(sha) = att.blob_sha256 else {
            return Ok(());
        };
        let mut tx = self.pool.begin().await.map_err(ServiceError::internal)?;
        slath_db::blobs::lock_blob(&mut tx, &sha).await?;
        if !slath_db::blobs::remove_attachment(&mut tx, a.repo.id, id, *by).await? {
            return Ok(());
        }
        if slath_db::blobs::delete_if_unused(&mut tx, &sha).await? {
            self.blobs
                .remove(&sha)
                .await
                .map_err(ServiceError::internal)?;
        }
        tx.commit().await.map_err(ServiceError::internal)?;
        self.audit(
            subject,
            "attachment.removed",
            crate::audit::Target::new("attachment", Some(id)).in_repo(*a.repo.id.as_uuid()),
            serde_json::json!({
                "sha256": sha,
                "uploader": att.uploader_id.map(|u| *u.as_uuid()),
            }),
        )
        .await;
        Ok(())
    }

    /// Shows removed attachment images in rendered Markdown as "Image
    /// removed by @x", and adds a "Remove image" button under the others for
    /// people who may remove them. Only images of repositories the
    /// subject can read are looked at.
    pub(crate) async fn mark_attachments(&self, subject: &Subject, html: String) -> Result<String> {
        let imgs = attachment_images(&html);
        if imgs.is_empty() {
            return Ok(html);
        }
        let mut found: HashMap<uuid::Uuid, (RepoAccess, Attachment)> = HashMap::new();
        let mut repos: Vec<(&str, &str)> = imgs.iter().map(|i| (i.ns, i.repo)).collect();
        repos.sort_unstable();
        repos.dedup();
        for (ns, repo) in repos {
            let Ok(a) = self.repo_access(subject, ns, repo, Action::RepoRead).await else {
                continue;
            };
            let ids: Vec<uuid::Uuid> = imgs
                .iter()
                .filter(|i| (i.ns, i.repo) == (ns, repo))
                .map(|i| i.id)
                .collect();
            for att in slath_db::blobs::attachments(&self.pool, a.repo.id, &ids).await? {
                found.insert(att.id, (a.clone(), att));
            }
        }
        let mut out = String::with_capacity(html.len());
        let mut at = 0;
        for img in &imgs {
            let Some((a, att)) = found.get(&img.id) else {
                continue;
            };
            out.push_str(&html[at..img.start]);
            at = img.end;
            if let Some(r) = &att.removed {
                let text = match self.user_name(r.by).await? {
                    Some(name) => format!("Image removed by @{}", escape(&name)),
                    None => "Image removed".to_owned(),
                };
                out.push_str(&format!(
                    r#"<span class="attachment-removed">{text}</span>"#
                ));
            } else {
                out.push_str(&html[img.start..img.end]);
                if self.may_remove_attachment(subject, a, att) {
                    // A quiet button on a line of its own under the image.
                    let icon = self.icons_url.get().map_or(String::new(), |u| {
                        format!(
                            r##"<svg class="icon" aria-hidden="true" focusable="false"><use href="{u}#trash-2"></use></svg>"##
                        )
                    });
                    out.push_str(&format!(
                        r#"<span class="attachment-remove"><a class="button button-quiet" href="/{}/{}/-/attachments/{}/remove">{icon}Remove image</a></span>"#,
                        a.repo.namespace, a.repo.name, att.id
                    ));
                }
            }
        }
        out.push_str(&html[at..]);
        Ok(out)
    }
}

/// An attachment's bytes, or that they were removed.
pub enum AttachmentBytes {
    File(tokio::fs::File),
    /// Removed, by this person while their account exists.
    Removed {
        by: Option<String>,
    },
}

/// An `<img>` tag of sanitized HTML that shows an attachment.
#[derive(Debug, PartialEq, Eq)]
struct AttachmentImg<'a> {
    start: usize,
    end: usize,
    ns: &'a str,
    repo: &'a str,
    id: uuid::Uuid,
}

/// The `<img>` tags whose `src` is an attachment path on this instance
/// (`/{ns}/{repo}/attachments/{id}/{name}`), in order.
fn attachment_images(html: &str) -> Vec<AttachmentImg<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = html[from..].find("<img ") {
        let start = from + i;
        let Some(len) = html[start..].find('>') else {
            break;
        };
        let end = start + len + 1;
        from = end;
        let tag = &html[start..end];
        let Some(src) = tag
            .find(" src=\"")
            .map(|p| &tag[p + 6..])
            .and_then(|t| t.find('"').map(|q| &t[..q]))
        else {
            continue;
        };
        let mut parts = src.strip_prefix('/').unwrap_or("").split('/');
        if let (Some(ns), Some(repo), Some("attachments"), Some(id), Some(_), None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) && let Ok(id) = id.parse()
            && !ns.is_empty()
            && !repo.is_empty()
        {
            out.push(AttachmentImg {
                start,
                end,
                ns,
                repo,
                id,
            });
        }
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_counts_read_as_numbers_people_say() {
        assert_eq!(pixel_count(40_000_000), "40 million");
        assert_eq!(pixel_count(15_000), "15,000");
        assert_eq!(pixel_count(999_999), "999,999");
        assert_eq!(pixel_count(100), "100");
    }

    #[test]
    fn filenames_lose_paths_and_controls() {
        assert_eq!(clean_filename("../../etc/passwd"), "passwd");
        assert_eq!(clean_filename("C:\\x\\a.png"), "a.png");
        assert_eq!(clean_filename("a\u{0}b\nc.txt"), "abc.txt");
        assert_eq!(clean_filename(".."), "file");
        assert_eq!(clean_filename(""), "file");
        assert_eq!(clean_filename(".htaccess"), "htaccess");
        assert!(clean_filename(&"é".repeat(300)).len() <= 255);
    }

    #[test]
    fn attachment_images_are_found_by_their_path() {
        let id = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
        let html = format!(
            r#"<p>a <img src="/al/re/attachments/{id}/x.png" alt="x"> b <img src="https://e.org/al/re/attachments/{id}/y.png"> <img src="/al/re/attachments/nope/z.png"> <img src="/al/re/attachments/{id}/a/b"></p>"#
        );
        let found = attachment_images(&html);
        assert_eq!(found.len(), 1);
        let f = &found[0];
        assert_eq!((f.ns, f.repo, f.id.to_string().as_str()), ("al", "re", id));
        assert_eq!(
            &html[f.start..f.end],
            format!(r#"<img src="/al/re/attachments/{id}/x.png" alt="x">"#)
        );
    }

    #[test]
    fn only_raster_images_are_inline() {
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(image_type(b"<svg xmlns=..."), None);
        assert_eq!(image_type(b"<!doctype html>"), None);
        assert_eq!(image_type(b"%PDF-1.7"), None);
    }
}
