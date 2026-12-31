//! Finding a planted commit, and getting the branch and the changes back.

use git::{BisectRun, GitError, Repo, Stop, Verdict};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct World {
    _dir: TempDir,
    work: PathBuf,
    repo: Repo,
    commits: Vec<String>,
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

impl World {
    /// `count` commits. `n` has the number of each, and from commit `broken` on there is a file `bug`.
    fn new(count: usize, broken: usize) -> Self {
        let dir = TempDir::new().unwrap();
        let work = dir.path().join("work");
        fs::create_dir(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Mona"),
            ("user.email", "mona@example.com"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            git(&work, &["config", key, value]);
        }
        // One call for all of them is a lot faster than three for each.
        let mut stream = String::new();
        for i in 1..=count {
            let (time, text) = (1_700_000_000 + i * 86_400, format!("{i}\n"));
            stream += &format!("commit refs/heads/main\ncommitter Mona <mona@example.com> {time} +0000\n");
            stream +=
                &format!("data {}\nnumber {i}\nM 644 inline n\ndata {}\n{text}", 7 + i.to_string().len(), text.len());
            if i == 1 {
                stream += "M 644 inline other\ndata 6\nother\n";
            }
            if i == broken {
                stream += "M 644 inline bug\ndata 4\nbug\n";
            }
            stream += "\n";
        }
        let file = dir.path().join("stream");
        fs::write(&file, stream).unwrap();
        let input = fs::File::open(&file).unwrap();
        let done = Command::new("git").current_dir(&work).args(["fast-import", "--quiet"]).stdin(input).status();
        assert!(done.unwrap().success());
        git(&work, &["reset", "-q", "--hard"]);
        let commits = git(&work, &["rev-list", "--reverse", "main"]).lines().map(str::to_owned).collect();
        let repo = Repo::open(&work).unwrap();
        Self { _dir: dir, work, repo, commits }
    }

    fn start(&self) -> git::Result<()> {
        self.repo.bisect_start("main", &self.commits[0])
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.work.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.work.join(file)).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.work, args)
    }

    #[track_caller]
    fn at(&self) -> git::Bisect {
        self.repo.bisect(None).unwrap().unwrap()
    }

    #[track_caller]
    fn is_back(&self) {
        assert_eq!(self.repo.operation().unwrap(), None);
        assert_eq!(self.git(&["symbolic-ref", "HEAD"]), "refs/heads/main");
        assert_eq!(&self.git(&["rev-parse", "HEAD"]), self.commits.last().unwrap());
        assert!(self.repo.stashes().unwrap().is_empty());
    }

    fn run(&self, command: &str) -> (git::Result<BisectRun>, String) {
        let mut said = String::new();
        let done = self.repo.bisect_run(command, &Stop::default(), &mut |text| said.push_str(text));
        (done, said)
    }
}

#[test]
fn a_planted_commit_among_100_is_found_by_hand() {
    let w = World::new(100, 63);
    w.start().unwrap();
    assert_eq!(w.at().left, Some((99, 6)));
    assert_eq!(w.at().start, "main");
    let mut answers = 0;
    while !w.at().is_over() {
        let verdict = if w.work.join("bug").exists() { Verdict::Bad } else { Verdict::Good };
        w.repo.bisect_mark(verdict, &w.at().at.0).unwrap();
        answers += 1;
    }
    assert!(answers <= 7, "{answers}");
    assert_eq!(w.at().found, Some((w.commits[62].clone(), "number 63".into())));
    assert!(w.repo.bisect_mark(Verdict::Good, &w.at().at.0).is_err());
    w.repo.bisect_end().unwrap();
    w.is_back();
}

#[test]
fn changes_come_back_as_they_were_staged_or_not() {
    let w = World::new(20, 9);
    w.write("n", "staged\n");
    w.git(&["add", "n"]);
    w.write("n", "later\n");
    w.write("other", "mine\n");
    w.write("test.sh", "test ! -e bug\n");
    let before = w.git(&["status", "--porcelain"]);
    w.start().unwrap();
    assert!(w.at().stashed);
    assert_eq!(w.read("other"), "other\n");
    // The app was closed: another `Repo` still knows it. The test that isn't committed is still there.
    let again = Repo::open(&w.work).unwrap();
    assert_eq!(again.bisect(None).unwrap().unwrap(), w.at());
    assert_eq!(w.run("sh test.sh").0.unwrap(), BisectRun::Over);
    assert_eq!(w.at().found.unwrap().0, w.commits[8]);
    // Aborting ends it the same way.
    again.abort_operation().unwrap();
    w.is_back();
    assert_eq!(w.git(&["status", "--porcelain"]), before);
    assert_eq!(
        (w.git(&["show", ":n"]), w.read("n"), w.read("other")),
        ("staged".into(), "later\n".into(), "mine\n".into())
    );
}

#[test]
fn giving_up_in_the_middle_keeps_what_a_test_changed() {
    let w = World::new(20, 9);
    w.write("other", "mine\n");
    w.start().unwrap();
    w.write("other", "changed by a test\n");
    w.repo.bisect_end().unwrap();
    assert_eq!(w.git(&["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(w.read("other"), "mine\n");
    let stashes = w.repo.stashes().unwrap();
    assert_eq!(stashes.len(), 1);
    assert!(stashes[0].message.contains("Changed during the bisect"), "{}", stashes[0].message);
}

#[test]
fn a_command_can_skip_and_its_output_is_heard() {
    let w = World::new(40, 30);
    w.start().unwrap();
    // More on stdout than a pipe holds.
    let (done, said) =
        w.run("head -c 200000 /dev/zero | tr '\\0' x; n=$(cat n); [ $n = 20 ] && exit 125; [ $n -lt 30 ]");
    assert_eq!(done.unwrap(), BisectRun::Over);
    assert!(said.len() > 400_000 && said.contains("number 30\n"), "{}", said.len());
    assert_eq!(w.at().found.unwrap().1, "number 30");
    w.repo.bisect_end().unwrap();
    w.is_back();
}

#[test]
fn if_everything_is_skipped_the_rest_is_named() {
    let w = World::new(5, 3);
    w.start().unwrap();
    assert_eq!(w.run("exit 125").0.unwrap(), BisectRun::Over);
    assert_eq!((w.at().found, w.at().maybe.len()), (None, 4));
    w.repo.bisect_end().unwrap();
    w.is_back();
}

#[test]
fn a_command_that_is_wrong_or_crashes_blames_no_commit() {
    let w = World::new(20, 9);
    w.start().unwrap();
    let at = w.at();
    for command in ["no-such-command-here", "kill -9 $$", " "] {
        assert!(w.run(command).0.is_err(), "{command}");
        assert_eq!(w.at(), at);
    }
}

#[test]
fn a_command_that_hangs_can_be_stopped() {
    let w = World::new(20, 9);
    w.start().unwrap();
    let at = w.at();
    let stop = Stop::default();
    let asked = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        asked.stop();
    });
    let start = Instant::now();
    assert_eq!(w.repo.bisect_run("sleep 60 & sleep 60", &stop, &mut |_| {}).unwrap(), BisectRun::Stopped);
    assert!(start.elapsed() < Duration::from_secs(20));
    assert_eq!(w.at(), at);
    w.repo.bisect_end().unwrap();
    w.is_back();
}

#[test]
fn a_file_that_a_commit_would_replace_stops_it_before_anything_moves() {
    let w = World::new(5, 3);
    // Only commits in the middle have `bug`, and it is ignored now.
    w.git(&["rm", "-q", "bug"]);
    w.write(".git/info/exclude", "bug\n");
    w.git(&["commit", "-qm", "removed"]);
    w.write("bug", "secret\n");
    w.write("other", "mine\n");
    let said = w.start().unwrap_err().to_string();
    assert!(said.contains("bug would be overwritten"), "{said}");
    assert_eq!((w.read("bug"), w.read("other")), ("secret\n".into(), "mine\n".into()));
    assert!(w.repo.stashes().unwrap().is_empty() && w.repo.operation().unwrap().is_none());
}

#[test]
fn the_two_commits_have_to_make_sense() {
    let w = World::new(5, 3);
    for (bad, good) in [("main", "main"), (w.commits[0].as_str(), "main"), ("main", "nothing"), ("main", "--all")] {
        assert!(matches!(w.repo.bisect_start(bad, good), Err(GitError::InvalidInput(_))), "{bad} {good}");
    }
    w.is_back();
    let day = |n: i64| 1_700_000_000 + n * 86_400;
    assert_eq!(w.repo.commit_before(day(3) + 5).unwrap().as_ref(), Some(&w.commits[2]));
    assert_eq!(w.repo.commit_before(day(0)).unwrap(), None);
}

#[test]
fn an_answer_for_another_commit_is_refused() {
    let w = World::new(20, 9);
    w.start().unwrap();
    let old = w.at().at.0;
    w.repo.bisect_mark(Verdict::Good, &old).unwrap();
    let now = w.at();
    assert!(w.repo.bisect_mark(Verdict::Bad, &old).is_err());
    assert_eq!(w.at(), now);
}

#[test]
fn one_that_was_started_in_a_terminal_works_too() {
    let w = World::new(20, 9);
    w.write("other", "mine\n");
    w.start().unwrap();
    // Ended elsewhere: its stash belongs to no later bisect.
    w.git(&["bisect", "reset"]);
    w.git(&["bisect", "start", "--term-old=fast", "--term-new=slow"]);
    assert_eq!((w.at().good, w.at().bad, w.at().left), ("fast".into(), "slow".into(), None));
    w.git(&["bisect", "slow", "main"]);
    w.git(&["bisect", "fast", &w.commits[0]]);
    assert!(!w.at().stashed);
    assert_eq!(w.run("test ! -e bug").0.unwrap(), BisectRun::Over);
    assert_eq!(w.at().found.unwrap().1, "number 9");
    w.repo.bisect_end().unwrap();
    assert_eq!((w.read("other"), w.repo.stashes().unwrap().len()), ("other\n".into(), 1));
}

#[test]
fn one_without_a_checkout_goes_on_in_the_terminal() {
    let w = World::new(20, 9);
    w.git(&["bisect", "start", "--no-checkout", "main", &w.commits[0]]);
    w.write("other", "mine\n");
    let now = w.at();
    assert!(now.elsewhere);
    assert_eq!(now.at.0, w.git(&["rev-parse", "BISECT_HEAD"]));
    let log = w.read(".git/BISECT_LOG");
    for at in [&now.at.0, w.commits.last().unwrap()] {
        assert!(w.repo.bisect_mark(Verdict::Good, at).unwrap_err().to_string().contains("in the terminal"));
    }
    assert!(w.run("true").0.unwrap_err().to_string().contains("in the terminal"));
    assert_eq!(w.read(".git/BISECT_LOG"), log);
    // It never touched the files, so what was changed stays where it is.
    w.repo.bisect_end().unwrap();
    w.is_back();
    assert_eq!(w.read("other"), "mine\n");
}
