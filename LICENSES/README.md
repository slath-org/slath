# Licenses

Copyright © 2026 Erich Seifert <dev@erichseifert.de>

| License | Applies to |
|---|---|
| [AGPL-3.0-or-later](AGPL-3.0-or-later.txt) | The server, web UI, and all crates unless stated otherwise |
| [Apache-2.0](Apache-2.0.txt) | Client SDK crates, the CI runner and the crates it shares with the server (`apps/slath-runner`, `crates/runner`, `crates/runner-protocol`, `crates/workflow`), and code examples in docs |
| [CC-BY-SA-4.0](CC-BY-SA-4.0.txt) | Documentation |
| [OFL-1.1](OFL-1.1.txt), [ISC](ISC.txt), [0BSD](0BSD.txt), [MIT](MIT.txt) | Third-party fonts, icons, and scripts bundled in the web UI (see [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md)) |
| [MPL-2.0](MPL-2.0.txt), [MIT](MIT.txt) | Rust crates in the binaries that have no license text of their own. `scripts/rust_notices.py` collects the texts of all crates; they come with each release and are in the image under `/usr/share/doc/slath/` |
| [MIT](../crates/workflow/tests/expressions/LICENSE) | GitHub's expression tests in `crates/workflow/tests/expressions` |

Every source file states its license with an `SPDX-License-Identifier` header.
Licensing Slath doesn't affect the license of repositories hosted on it.
