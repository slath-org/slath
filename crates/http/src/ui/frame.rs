// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! The parts that most pages share, each a template of its own.
//!
//! What a page's template inherits, includes, or calls as a macro is
//! compiled once more for that page. The parts here are compiled once for
//! all pages: checking this crate takes 40% less time and a third less
//! memory than with these parts as includes and macros.

use askama::Template;

use super::PageCtx;
use super::repos::RepoHeader;

/// A template that other templates insert as it is, since it has escaped
/// its own values.
macro_rules! part {
    ($(#[$doc:meta])* $name:ident, $path:literal, $($field:ident: $type:ty),+) => {
        $(#[$doc])*
        #[derive(Template)]
        #[template(path = $path)]
        pub struct $name<'a> {
            $($field: &'a $type),+
        }

        impl askama::filters::HtmlSafe for $name<'_> {}
    };
}

part!(
    /// An icon of the sprite.
    Icon, "frame/icon.html", url: str, name: str
);
part!(
    /// The font, the logo, the styles, and the scripts of every page.
    HeadLinks, "frame/head.html", ctx: PageCtx
);
part!(
    /// The end of the top bar: search, the viewer's places, and the menu.
    NavEnd, "frame/nav_end.html", ctx: PageCtx
);
part!(
    /// The list of shortcuts and the command palette.
    Dialogs, "frame/dialogs.html", ctx: PageCtx
);
part!(
    /// A repository's name, facts, buttons, tabs, and notices.
    RepoContext, "frame/repo_context.html", ctx: PageCtx, header: RepoHeader
);
part!(
    /// The side menu of a repository.
    RepoMenu, "frame/repo_menu.html", ctx: PageCtx, header: RepoHeader
);

impl PageCtx {
    #[must_use]
    pub fn icon<'a>(&'a self, name: &'a str) -> Icon<'a> {
        let url = &self.icons_url;
        Icon { url, name }
    }

    #[must_use]
    pub fn head_links(&self) -> HeadLinks<'_> {
        HeadLinks { ctx: self }
    }

    #[must_use]
    pub fn nav_end(&self) -> NavEnd<'_> {
        NavEnd { ctx: self }
    }

    #[must_use]
    pub fn dialogs(&self) -> Dialogs<'_> {
        Dialogs { ctx: self }
    }
}

impl RepoHeader {
    #[must_use]
    pub fn context<'a>(&'a self, ctx: &'a PageCtx) -> RepoContext<'a> {
        RepoContext { ctx, header: self }
    }

    #[must_use]
    pub fn menu<'a>(&'a self, ctx: &'a PageCtx) -> RepoMenu<'a> {
        RepoMenu { ctx, header: self }
    }
}
