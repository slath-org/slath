// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! `slath admin actions-mirror`: repositories with actions, copied from
//! other servers.

use slath_tests::files::serve;
use slath_tests::server::{GitClient, TestRepo};

use crate::ci_runs::commit;
use crate::work_orders::World;

const CONFIG: &str = "[ci]\naction_sources = [\"bob\"]\n\
    [import]\nallow_http = true\nallow_networks = [\"127.0.0.0/8\"]\n";

#[test]
fn conf_ci_07_an_administrator_mirrors_actions() {
    let w = World::start_with(CONFIG);
    let (git, tmp) = (GitClient::new(), tempfile::tempdir().unwrap());
    let (dir, upstream) = (tmp.path().join("work"), tmp.path().join("tool.git"));
    std::fs::create_dir(&dir).unwrap();
    git.ok(tmp.path(), &["init", "-q", "--bare", "tool.git"]);
    git.ok(&dir, &["init", "-qb", "main"]);
    let publish = |text: &str, refs: &[&str]| {
        commit(&git, &dir, &[("action.yml", text)]);
        git.ok(
            &dir,
            &[&["push", "-qf", upstream.to_str().unwrap()], refs].concat(),
        );
        git.ok(&upstream, &["update-server-info"]);
        git.ok(&dir, &["rev-parse", "HEAD"]).trim().to_owned()
    };
    let url = format!("http://127.0.0.1:{}/tool.git", serve(tmp.path().to_owned()));
    let sync = |more: &[&str]| {
        let start = ["admin", "actions-mirror", "sync"];
        let (is_done, said, error) = w.s.slath(&[&start, more].concat(), None);
        (is_done, format!("{said}{error}").trim().to_owned())
    };
    let refs = |namespace: &'static str, name: &'static str| {
        let at = w.s.repo_path(&TestRepo { namespace, name });
        let format = "--format=%(refname) %(objectname)";
        let all = git.ok(&at, &["for-each-ref", format, "refs/heads", "refs/tags"]);
        all.lines().map(str::to_owned).collect::<Vec<_>>()
    };

    // One of its branches has the name of one that Slath makes itself.
    let all = ["HEAD:main", "HEAD:old", "HEAD:mr/7", "HEAD:refs/tags/v1"];
    let first = publish("one", &all);
    let done = (true, "created bob/tool (branches: 2, tags: 1)".to_owned());
    assert_eq!(sync(&[&url]), done);
    let names = ["refs/heads/main", "refs/heads/old", "refs/tags/v1"];
    assert_eq!(
        refs("bob", "tool"),
        names.map(|name| format!("{name} {first}"))
    );
    let visibility = "SELECT string_agg(name || ' ' || visibility, ', ' ORDER BY name)
         FROM repositories WHERE name IN ('tool', 'copy')";
    assert_eq!(w.s.db.query_one(visibility), "tool internal");

    // It follows, also where something was moved. What's gone stays, since
    // workflows may use it.
    git.ok(&dir, &["checkout", "-q", "--orphan", "again"]);
    let second = publish("two", &["HEAD:main", "HEAD:refs/tags/v1", ":old"]);
    let done = (true, "updated bob/tool (branches: 2, tags: 1)".to_owned());
    assert_eq!(sync(&[&url]), done);
    let now = [&second, &first, &second];
    let now: Vec<String> = names
        .iter()
        .zip(now)
        .map(|(name, at)| format!("{name} {at}"))
        .collect();
    assert_eq!(refs("bob", "tool"), now);

    // Nobody's work is overwritten.
    let before = refs("alice", "demo");
    let (is_done, said) = sync(&[&url, "--as", "alice/demo"]);
    assert!(
        !is_done && said.contains("alice/demo exists and isn’t a mirror"),
        "{said}"
    );
    let (is_done, said) = sync(&[&url.replace("tool.git", "other/tool.git")]);
    assert!(
        !is_done && said.contains("bob/tool exists and isn’t a mirror"),
        "{said}"
    );
    assert_eq!((refs("alice", "demo"), refs("bob", "tool")), (before, now));

    let (is_done, said) = sync(&[&url, "--as", "alice/copy", "--public"]);
    assert!(
        is_done && said.contains("Jobs don't look for actions there yet"),
        "{said}"
    );
    assert_eq!(w.s.db.query_one(visibility), "copy public, tool internal");

    // One that's archived stays as it is.
    let archived = |is: &str| {
        let sql = format!("UPDATE repositories SET state = '{is}' WHERE name = 'copy'");
        w.s.db.execute(&sql);
        sync(&[&url, "--as", "alice/copy"])
    };
    let (is_done, said) = archived("archived");
    assert!(
        !is_done && said.contains("alice/copy is archived or deleted"),
        "{said}"
    );
    assert!(archived("active").0);

    // After a typo, the name is free for the right address.
    let (is_done, said) = sync(&[&url.replace("/tool", "/toll/late"), "--as", "bob/late"]);
    assert!(!is_done && !said.contains("internal"), "{said}");
    let left = "SELECT count(*)::text FROM repositories WHERE name = 'late'";
    assert_eq!(w.s.db.query_one(left), "0");
    let (is_done, said) = sync(&[&url, "--as", "bob/late"]);
    assert!(is_done, "{said}");

    // Only where imports may go.
    for url in [
        "https://169.254.169.254/x.git",
        "file:///etc",
        "https://10.0.0.1/x.git",
    ] {
        let (is_done, said) = sync(&[url, "--as", "bob/x"]);
        assert!(!is_done, "{url}: {said}");
    }
}
