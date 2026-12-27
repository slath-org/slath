// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Starts a `slath serve` with a fresh database and data directory for the
//! documentation's screenshots, with the made-up people, organization, and
//! repository of `tests/docs-shots/seed.toml` and their tokens; prints
//! `SLATH_E2E_URL=<base url>` and `SLATH_DOCS_SECRETS=<dir>` (the tokens the
//! seed scripts use), and runs until stdin closes. scripts/docs-screenshots.sh
//! pushes the history and opens the merge requests, then captures the pages.
//! The runs of CI are made here, since their times have to be known.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};

use slath_tests::server::Instance;

mod docs_ci;

/// The password of every sample person. Nothing here is secret: the
/// instance lives as long as the run.
const PASSWORD: &str = "docs screenshots password";

fn main() {
    let inst = Instance::new("[ci]\nenabled = true\n");
    let seed = inst.dir.path().join("seed");
    let secrets = seed.join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    for user in ["ada", "lin", "sam", "noor"] {
        std::fs::write(secrets.join(format!("{user}-password")), PASSWORD).unwrap();
    }
    std::fs::write(
        seed.join("seed.toml"),
        include_str!("../docs-shots/seed.toml"),
    )
    .unwrap();
    let server = inst.start(&[]);
    let file = seed.join("seed.toml");
    let (ok, out, err) = server.slath(&["admin", "apply", file.to_str().unwrap()], None);
    assert!(ok, "slath admin apply: {out}{err}");
    docs_ci::seed(&server, PASSWORD);
    println!("SLATH_E2E_URL={}", server.base());
    println!("SLATH_DOCS_SECRETS={}", secrets.display());
    std::io::stdout().flush().unwrap();
    let mut sink = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut sink);
    drop(server);
}
