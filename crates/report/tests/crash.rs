//! One test, because a process has one panic hook and one folder for its reports.

use report::crash;
use std::panic::catch_unwind;
use std::{fs, thread};

const TITLE: &str = "Zażółć the merger with Initech";
const TOKEN: &str = concat!("gho_", "0123456789abcdefghijklmnopqrstuvwxyz");
const HOME: &str = "/Users/mona.lisa/Secret Client";

#[test]
fn a_report_has_nothing_private() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().join("deep/crashes");
    crash::install(&folder, "0.1.0", "abc1234");
    crash::on_page("Issue { repo: \"initech/merger\", number: 7 }");

    // Read at run time, as if they came from GitHub.
    let own = |text: &str| std::hint::black_box(text.to_owned());
    let (title, token, home) = (own(TITLE), own(TOKEN), own(HOME));
    let panics: [Box<dyn Fn() + Send + std::panic::UnwindSafe + std::panic::RefUnwindSafe>; 7] = [
        Box::new({
            let title = title.clone();
            move || assert!(title[..3].is_empty())
        }),
        Box::new({
            let (home, token) = (home.clone(), token.clone());
            move || panic!("{home}/notes.txt can't be read with {token}")
        }),
        Box::new({
            let (title, token) = (title.clone(), token.clone());
            move || assert_eq!(title, token)
        }),
        Box::new({
            let home = home.clone();
            move || std::hint::black_box(Err::<(), _>(format!("{home} is gone"))).unwrap()
        }),
        Box::new({
            let title = title.clone();
            move || std::hint::black_box(None::<()>).expect(&title)
        }),
        Box::new({
            let token = token.clone();
            move || std::panic::panic_any(token.clone())
        }),
        Box::new(|| panic!("The list has no row in front")),
    ];
    for go in panics {
        // The name of a thread isn't told either.
        assert!(thread::Builder::new().name("mona.lisa".into()).spawn(go).unwrap().join().is_err());
    }
    let reports = crash::reports(&folder);
    assert_eq!(reports.len(), 7);
    for report in &reports {
        let text = &report.text;
        for private in ["merger", "Initech", "initech", "Za", "mona", "Secret", "Users", "gho_", "16C7e42F", "notes"] {
            assert!(!text.contains(private), "{private} is in {text}");
        }
        assert!(text.starts_with("Oxel 0.1.0 (abc1234)\n"), "{text}");
        assert!(text.contains("Page: Issue\n") && text.contains("Place: crates/report/tests/crash.rs:"), "{text}");
        // Windows only knows the names of functions with debug information, which CI builds without.
        assert!(cfg!(windows) || text.contains("a_report_has_nothing_private"), "{text}");
        assert!(text.contains("Functions, the last one first:\n") && text.len() <= 16 << 10, "{text}");
    }
    assert!(reports[0].text.contains("Message: The list has no row in front\n"));
    assert!(reports[3].text.contains("Message: called `Result::unwrap()` on an `Err` value (the rest is left out)"));

    assert!(catch_unwind(|| crash::caught(|| panic!("a drawing"))).is_err());
    assert_eq!(crash::reports(&folder).len(), 7);

    // Ten at most, whatever was there before. The files of others stay.
    fs::write(folder.join("0000000000001-1-0.txt"), "old").unwrap();
    fs::write(folder.join("notes.md"), "mine").unwrap();
    fs::write(folder.join("000-notes.txt"), "private").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(folder.join("notes.md"), folder.join("0000000000000-1-2.txt")).unwrap();
    assert!(crash::reports(&folder).iter().all(|r| r.text != "private" && r.text != "mine"));
    for _ in 0..5 {
        assert!(catch_unwind(|| panic!("again")).is_err());
    }
    let reports = crash::reports(&folder);
    assert_eq!(reports.len(), 10);
    assert!(reports.iter().all(|report| report.text != "old") && folder.join("notes.md").exists());

    assert!(folder.join("000-notes.txt").exists());
    #[cfg(unix)]
    assert!(folder.join("0000000000000-1-2.txt").is_symlink());

    // Oxel went on after all of them and ends in the usual way. Those of earlier runs stay.
    fs::write(folder.join("0000000000002-1-0.txt"), "earlier").unwrap();
    let same_number = format!("0000000000003-{}-0.txt", std::process::id());
    fs::write(folder.join(same_number), "earlier too").unwrap();
    crash::ended();
    assert_eq!(crash::reports(&folder).into_iter().map(|r| r.text).collect::<Vec<_>>(), ["earlier too", "earlier"]);
}
