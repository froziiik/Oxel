//! Staging and discarding parts of a file: lines, words and halves of a hunk.

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use git::{GitError, Kind, Pick, Piece, Repo, hunk_text, split_hunk, whitespace_rows, with_words, word_pair};
use tempfile::TempDir;

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("LC_ALL", "C")
        .args(args);
    command
}

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    let out = command(dir, args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

struct World {
    dir: TempDir,
    repo: Repo,
}

const FILE: &str = "a file.txt";

impl World {
    /// A repository where `FILE` was committed as `old` and is now `new`.
    fn new(old: &[u8], new: &[u8]) -> Self {
        Self::with(&[], old, new)
    }

    fn with(config: &[(&str, &str)], old: &[u8], new: &[u8]) -> Self {
        let dir = TempDir::new().unwrap();
        let at = dir.path();
        git(at, &["init", "-q", "-b", "main"]);
        for (key, value) in
            [("user.name", "T"), ("user.email", "t@oxel.dev"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
        {
            git(at, &["config", key, value]);
        }
        for (key, value) in config {
            git(at, &["config", key, value]);
        }
        fs::write(at.join(FILE), old).unwrap();
        fs::write(at.join("other.txt"), "other\n").unwrap();
        git(at, &["add", "-A"]);
        git(at, &["commit", "-q", "-m", "base"]);
        fs::write(at.join(FILE), new).unwrap();
        let repo = Repo::open(at).unwrap();
        Self { dir, repo }
    }

    fn at(&self) -> &Path {
        self.dir.path()
    }

    fn patch(&self, staged: bool) -> String {
        self.repo.diff_file(FILE, None, staged).unwrap()
    }

    fn index(&self) -> Vec<u8> {
        git(self.at(), &["cat-file", "blob", &format!(":{FILE}")])
    }

    fn file(&self) -> Vec<u8> {
        fs::read(self.at().join(FILE)).unwrap()
    }

    fn stage(&self, wanted: &[&str]) {
        let patch = self.patch(false);
        self.repo.stage_lines(FILE, &patch, &rows(&patch, wanted), false).unwrap();
    }
}

/// The rows of whole lines of a patch, with their sign.
#[track_caller]
fn rows(patch: &str, wanted: &[&str]) -> Vec<usize> {
    let lines: Vec<&str> = patch.split('\n').collect();
    wanted.iter().map(|w| lines.iter().position(|l| l == w).unwrap_or_else(|| panic!("no {w:?} in\n{patch}"))).collect()
}

#[track_caller]
fn same(got: &[u8], wanted: &[u8]) {
    assert_eq!(String::from_utf8_lossy(got), String::from_utf8_lossy(wanted));
}

#[test]
fn words_are_staged_like_with_an_edited_hunk() {
    let old = b"one\nlet total = add(price, tax);\nthree\n";
    let new = b"one\nlet sum = add(price, taxes, tip);\nthree\n";
    let ours = World::new(old, new);
    let patch = ours.patch(false);
    let pair = word_pair(&patch, rows(&patch, &["+let sum = add(price, taxes, tip);"])[0]).unwrap();
    assert_eq!(pair, word_pair(&patch, pair.removed_row).unwrap());
    let changes: Vec<_> = pair.pieces.iter().filter(|p| matches!(p, Piece::Changed { .. })).collect();
    let changed = |old: &str, new: &str| Piece::Changed { old: old.into(), new: new.into() };
    assert_eq!(changes, [&changed("total", "sum"), &changed("tax", "taxes, tip")]);
    let wanted = "let sum = add(price, tax);";
    assert_eq!(with_words(&pair.pieces, |i| i == 0), wanted);
    ours.repo.stage_pick(FILE, &patch, &Pick::words(pair.added_row, [0]), false).unwrap();

    let theirs = World::new(old, new);
    let editor = theirs.at().join(".git/editor.sh");
    fs::write(&editor, format!("#!/bin/sh\nsed -i.bak 's/^+let.*/+{wanted}/' \"$1\"\n")).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o755)).unwrap();
    let mut add = command(theirs.at(), &["add", "-p", FILE])
        .env("GIT_EDITOR", format!("sh '{}'", editor.display().to_string().replace('\\', "/")))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    add.stdin.take().unwrap().write_all(b"e\n").unwrap();
    assert!(add.wait().unwrap().success());

    same(&ours.index(), format!("one\n{wanted}\nthree\n").as_bytes());
    let entry = |w: &World| git(w.at(), &["ls-files", "-s"]);
    assert_eq!(entry(&ours), entry(&theirs));
    same(&ours.file(), new);

    // And one word back out of the index.
    ours.repo.stage(&[FILE]).unwrap();
    let patch = ours.patch(true);
    ours.repo.stage_pick(FILE, &patch, &Pick::words(pair.added_row, [0]), true).unwrap();
    same(&ours.index(), b"one\nlet total = add(price, taxes, tip);\nthree\n");
}

#[test]
fn a_word_is_discarded_and_brought_back() {
    let new = b"x = 1 + 3;\r\nkeep\nlast";
    let world = World::new(b"x = 1 + 2;\r\nkeep\nlast", b"y = 1 + 3;\r\nkeep\nlast");
    let patch = world.patch(false);
    let row = rows(&patch, &["+y = 1 + 3;\r"])[0];
    let gone = world.repo.discard_pick(FILE, &patch, &Pick::words(row, [0])).unwrap();
    same(&world.file(), new);
    same(&world.index(), b"x = 1 + 2;\r\nkeep\nlast");
    world.repo.undo_discard(&gone).unwrap();
    same(&world.file(), b"y = 1 + 3;\r\nkeep\nlast");
    assert!(!world.repo.snapshots().unwrap().is_empty());
}

#[test]
fn a_line_lands_where_the_one_it_replaces_was() {
    let world = World::new(b"alpha one\nbeta two\nend\n", b"alpha 1\nbeta 2\nend\n");
    world.stage(&["-alpha one", "+alpha 1"]);
    same(&world.index(), b"alpha 1\nbeta two\nend\n");
}

#[test]
fn line_ends_and_a_missing_last_one_stay() {
    // Both kinds in one file, and nothing after the last line.
    let world = World::new(b"a\r\nb\nc\r\nd", b"A\r\nb\nC\r\nd\nmore");
    world.stage(&["-c\r", "+C\r"]);
    same(&world.index(), b"a\r\nb\nC\r\nd");
    world.stage(&["+more"]);
    same(&world.index(), b"a\r\nb\nC\r\nd\nmore");
    same(&world.file(), b"A\r\nb\nC\r\nd\nmore");
    let patch = world.patch(true);
    world.repo.stage_lines(FILE, &patch, &rows(&patch, &["+more"]), true).unwrap();
    same(&world.index(), b"a\r\nb\nC\r\nd\n");
}

#[test]
fn converted_line_ends_stay_on_disk() {
    let world = World::with(&[("core.autocrlf", "true")], b"a\r\nb\r\nc\r\nd\r\ne\r\n", b"A\r\nb\r\nc\r\nd\r\nE\r\n");
    let patch = world.patch(false);
    world.repo.stage_lines(FILE, &patch, &rows(&patch, &["-a", "+A"]), false).unwrap();
    same(&world.index(), b"A\nb\nc\nd\ne\n");
    let patch = world.patch(false);
    let gone = world.repo.discard_lines(FILE, &patch, &rows(&patch, &["-e", "+E"])).unwrap();
    same(&world.file(), b"A\r\nb\r\nc\r\nd\r\ne\r\n");
    world.repo.undo_discard(&gone).unwrap();
    same(&world.file(), b"A\r\nb\r\nc\r\nd\r\nE\r\n");
}

#[test]
fn a_file_that_changed_since_is_left_alone() {
    let world = World::new(b"a\nb\nc\n", b"a\nB\nc\n");
    let patch = world.patch(false);
    let picked = rows(&patch, &["-b", "+B"]);
    let now = b"new\na\nB\nc\n";
    fs::write(world.at().join(FILE), now).unwrap();
    assert!(matches!(world.repo.discard_lines(FILE, &patch, &picked), Err(GitError::Changed(_))));
    same(&world.file(), now);
    // The index is as it was drawn, so this is what the user saw.
    world.repo.stage_lines(FILE, &patch, &picked, false).unwrap();
    same(&world.index(), b"a\nB\nc\n");
    // Now it isn't any more.
    assert!(matches!(world.repo.stage_lines(FILE, &patch, &picked, false), Err(GitError::Changed(_))));
    same(&world.index(), b"a\nB\nc\n");
}

#[test]
fn undo_refuses_after_another_change() {
    let world = World::new(b"a\n", b"b\n");
    let gone = world.repo.discard(&[FILE]).unwrap();
    same(&world.file(), b"a\n");
    fs::write(world.at().join(FILE), "mine\n").unwrap();
    assert!(matches!(world.repo.undo_discard(&gone), Err(GitError::UndoBlocked(_))));
    same(&world.file(), b"mine\n");
}

#[cfg(unix)]
#[test]
fn whole_files_come_back_with_their_bytes_and_permissions() {
    let world = World::with(&[("core.autocrlf", "input")], b"a\n", b"a\r\nb\n");
    let at = world.at();
    let script = at.join("new/run.sh");
    fs::create_dir(at.join("new")).unwrap();
    fs::write(&script, "#!/bin/sh\r\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("other.txt", at.join("link")).unwrap();
    fs::remove_file(at.join("other.txt")).unwrap();
    world.repo.intend_to_add(&["link"]).unwrap();
    let before = git(at, &["status", "--porcelain=v2", "-uall"]);
    let gone = world.repo.discard(&[FILE, "new/run.sh", "link", "other.txt"]).unwrap();
    assert!(git(at, &["status", "--porcelain=v2", "-uall"]).is_empty());
    assert!(!script.exists() && at.join("other.txt").exists());
    world.repo.undo_discard(&gone).unwrap();
    assert_eq!(git(at, &["status", "--porcelain=v2", "-uall"]), before);
    same(&world.file(), b"a\r\nb\n");
    same(&fs::read(&script).unwrap(), b"#!/bin/sh\r\n");
    assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(fs::read_link(at.join("link")).unwrap(), Path::new("other.txt"));
}

#[test]
fn a_repository_inside_and_a_way_out_are_left_alone() {
    let world = World::new(b"a\n", b"b\n");
    let inner = world.at().join("inner");
    fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    fs::write(inner.join("work.txt"), "work\n").unwrap();
    assert!(world.repo.discard(&[FILE, "inner/"]).is_err());
    assert!(inner.join("work.txt").exists());
    same(&world.file(), b"b\n");

    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("f"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), world.at().join("out")).unwrap();
    // Unlike a link this needs no rights on Windows, and leads out just the same.
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(world.at().join("out"))
            .arg(outside.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(world.repo.discard(&["out/f"]).is_err());
    assert!(world.repo.discard(&["../f"]).is_err());
    assert!(outside.path().join("f").exists());
}

#[test]
fn a_hunk_is_split() {
    let world = World::new(b"1\n2\n3\n4\n5\n6\n7\n8", b"1\nTWO\n3\n4\nFIVE\n6\n7\nEIGHT");
    let patch = world.patch(false);
    let header = patch.split('\n').position(|l| l.starts_with("@@")).unwrap();
    let cut = split_hunk(&patch, header).unwrap();
    let headers: Vec<(usize, &str)> = cut.split('\n').enumerate().filter(|(_, l)| l.starts_with("@@")).collect();
    let texts: Vec<&str> = headers.iter().map(|(_, l)| *l).collect();
    assert_eq!(texts, ["@@ -1,3 +1,3 @@", "@@ -4,3 +4,3 @@", "@@ -7,2 +7,2 @@"]);
    assert_eq!(split_hunk(&cut, headers[0].0), None);
    world.repo.stage_lines(FILE, &cut, &[headers[2].0], false).unwrap();
    same(&world.index(), b"1\n2\n3\n4\n5\n6\n7\nEIGHT");
    let gone = world.repo.discard_lines(FILE, &cut, &[headers[1].0]).unwrap();
    same(&world.file(), b"1\nTWO\n3\n4\n5\n6\n7\nEIGHT");
    world.repo.undo_discard(&gone).unwrap();
    same(&world.file(), b"1\nTWO\n3\n4\nFIVE\n6\n7\nEIGHT");
}

#[test]
fn only_spaces() {
    let old = b"fn a() {\nif x {\ngo();\n} // if\n}\nlet y = 1;\n";
    let new = b"fn a() {\n    if x {\n        go();\n    } // if\n}\n\nlet y = 2;\nfn b() {\n\n}\n";
    let world = World::new(old, new);
    let patch = world.patch(false);
    world.repo.stage_lines(FILE, &patch, &whitespace_rows(&patch), false).unwrap();
    // The empty line stands next to real changes, so it isn't only about spaces.
    same(&world.index(), b"fn a() {\n    if x {\n        go();\n    } // if\n}\nlet y = 1;\n");
}

#[test]
fn new_and_deleted_files_by_line() {
    let world = World::new(b"a\nb\n", b"a\nb\n");
    let new = "run me.sh";
    fs::write(world.at().join(new), "one\ntwo\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(world.at().join(new), fs::Permissions::from_mode(0o755)).unwrap();
    let patch = world.repo.diff_file(new, None, false).unwrap();
    world.repo.stage_lines(new, &patch, &rows(&patch, &["+two"]), false).unwrap();
    let entry = || String::from_utf8(git(world.at(), &["ls-files", "-s", new])).unwrap();
    assert!(entry().starts_with(if cfg!(unix) { "100755 " } else { "100644 " }));
    same(&git(world.at(), &["cat-file", "blob", ":run me.sh"]), b"two\n");
    assert!(world.repo.stage_lines(new, &patch, &rows(&patch, &["+two"]), false).is_err());
    let patch = world.repo.diff_file(new, None, true).unwrap();
    world.repo.stage_lines(new, &patch, &rows(&patch, &["+two"]), true).unwrap();
    assert_eq!(entry(), "");

    fs::remove_file(world.at().join(FILE)).unwrap();
    let patch = world.patch(false);
    world.repo.stage_lines(FILE, &patch, &rows(&patch, &["-a"]), false).unwrap();
    same(&world.index(), b"b\n");
    let patch = world.patch(false);
    world.repo.stage_lines(FILE, &patch, &rows(&patch, &["-b"]), false).unwrap();
    assert!(git(world.at(), &["ls-files", FILE]).is_empty());
    let patch = world.patch(true);
    world.repo.stage_lines(FILE, &patch, &rows(&patch, &["-b"]), true).unwrap();
    same(&world.index(), b"b\n");
    let patch = world.patch(false);
    let gone = world.repo.discard_lines(FILE, &patch, &rows(&patch, &["-b"])).unwrap();
    same(&world.file(), b"b\n");
    world.repo.undo_discard(&gone).unwrap();
    assert!(!world.at().join(FILE).exists());
}

#[cfg(unix)]
#[test]
fn permissions_and_what_is_no_text() {
    let world = World::new(b"a\nb\xff\nc\n", b"A\nb\xff\nc\n");
    let path = world.at().join(FILE);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    world.stage(&["-a", "+A"]);
    same(&world.index(), b"A\nb\xff\nc\n");
    let index = git(world.at(), &["ls-files", "-s", FILE]);
    assert!(index.starts_with(b"100644 "), "the mode wasn't chosen");
    fs::write(&path, b"A\nx\xff\nc\n").unwrap();
    let patch = world.patch(false);
    let all: Vec<usize> = patch.split('\n').enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(i, _)| i).collect();
    assert!(world.repo.stage_lines(FILE, &patch, &all, false).is_err());
    assert_eq!(git(world.at(), &["ls-files", "-s", FILE]), index);
    fs::write(&path, b"A\nb\xff\nD\n").unwrap();
    let patch = world.patch(false);
    world.repo.discard_lines(FILE, &patch, &rows(&patch, &["+D", "-c"])).unwrap();
    assert_eq!(world.file(), b"A\nb\xff\nc\n");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
}

#[cfg(unix)]
#[test]
fn a_file_that_became_a_link_goes_whole() {
    let world = World::new(b"a\n", b"a\n");
    fs::remove_file(world.at().join(FILE)).unwrap();
    std::os::unix::fs::symlink("other.txt", world.at().join(FILE)).unwrap();
    let patch = world.patch(false);
    assert!(world.repo.stage_lines(FILE, &patch, &rows(&patch, &["-a"]), false).is_err());
    assert!(world.repo.discard_lines(FILE, &patch, &rows(&patch, &["-a"])).is_err());
    same(&fs::read(world.at().join("other.txt")).unwrap(), b"other\n");
}

#[test]
fn intended_and_assumed() {
    let world = World::new(b"a\n", b"b\n");
    fs::write(world.at().join("new.txt"), "new\n").unwrap();
    world.repo.intend_to_add(&["new.txt"]).unwrap();
    let kind = |path: &str| {
        let files = world.repo.status().unwrap().files;
        files.into_iter().find(|f| f.path == path).map(|f| (f.staged, f.unstaged))
    };
    assert_eq!(kind("new.txt"), Some((None, Some(Kind::Added))));
    let patch = world.repo.diff_file("new.txt", None, false).unwrap();
    world.repo.stage_lines("new.txt", &patch, &rows(&patch, &["+new"]), false).unwrap();
    assert_eq!(kind("new.txt"), Some((Some(Kind::Added), None)));
    world.repo.unstage(&["new.txt"]).unwrap();
    assert_eq!(kind("new.txt"), Some((None, Some(Kind::Untracked))));

    world.repo.assume_unchanged(&[FILE], true).unwrap();
    assert_eq!(kind(FILE), None);
    assert_eq!(world.repo.assumed_unchanged().unwrap(), [FILE]);
    world.repo.assume_unchanged(&[FILE], false).unwrap();
    assert_eq!(kind(FILE), Some((None, Some(Kind::Modified))));
    assert!(world.repo.assumed_unchanged().unwrap().is_empty());
}

/// Any part, then the rest, is the same as all at once. And what is taken back was as before.
fn any_part_and_the_rest(mut seed: u64) {
    let mut random = move |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let ends = ["\n", "\r\n"];
    for round in 0..10 {
        let mut old: Vec<String> =
            (0..random(14)).map(|_| format!("w{} x{}{}", random(5), random(3), ends[random(2) as usize])).collect();
        let mut new = vec![];
        for line in &old {
            match random(5) {
                0 => {}
                1 => new.push(line.replace('w', "v")),
                2 => new.extend([format!("n{}\n", random(4)), line.clone()]),
                _ => new.push(line.clone()),
            }
        }
        new.push("z\n".into());
        for side in [&mut old, &mut new] {
            if let Some(last) = side.last_mut().filter(|_| random(3) == 0) {
                *last = last.trim_end().into();
            }
        }
        let (old, new) = (old.concat(), new.concat());
        let world = World::new(old.as_bytes(), new.as_bytes());
        let patch = world.patch(false);
        let start = patch.split('\n').position(|l| l.starts_with("@@")).unwrap();
        let changed = |l: &str| l.starts_with(['+', '-']);
        let part: Vec<usize> = (patch.split('\n').enumerate().skip(start))
            .filter(|(_, l)| changed(l) && random(2) == 0)
            .map(|(i, _)| i)
            .collect();
        world.repo.stage_lines(FILE, &patch, &part, false).unwrap();
        same(&world.file(), new.as_bytes());
        let staged = world.index();
        let all = |patch: &str| -> Vec<usize> {
            patch.split('\n').enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(i, _)| i).collect()
        };
        let rest = world.patch(false);
        world.repo.stage_lines(FILE, &rest, &all(&rest), false).unwrap();
        same(&world.index(), new.as_bytes());
        world.repo.unstage(&[FILE]).unwrap();
        world.repo.stage_lines(FILE, &patch, &part, false).unwrap();
        assert_eq!(world.index(), staged, "round {round}");
        let back = world.patch(true);
        world.repo.stage_lines(FILE, &back, &all(&back), true).unwrap();
        same(&world.index(), old.as_bytes());
        let patch = world.patch(false);
        let gone = world.repo.discard_lines(FILE, &patch, &all(&patch)).unwrap();
        same(&world.file(), old.as_bytes());
        world.repo.undo_discard(&gone).unwrap();
        same(&world.file(), new.as_bytes());
    }
}

/// Side by side, since each round starts git some fifty times.
#[test]
fn any_part_and_the_rest_make_the_whole_1() {
    any_part_and_the_rest(7);
}

#[test]
fn any_part_and_the_rest_make_the_whole_2() {
    any_part_and_the_rest(1_001);
}

#[test]
fn any_part_and_the_rest_make_the_whole_3() {
    any_part_and_the_rest(20_002);
}

#[test]
fn any_part_and_the_rest_make_the_whole_4() {
    any_part_and_the_rest(300_003);
}

#[test]
fn unstaging_everything_leaves_files_that_are_only_tracked() {
    let w = World::new(b"one\n", b"two\n");
    let at = w.dir.path();
    fs::write(at.join("tracked [1].txt"), "tracked\n").unwrap();
    fs::write(at.join("staged.txt"), "staged\n").unwrap();
    git(at, &["add", FILE, "staged.txt"]);
    git(at, &["--literal-pathspecs", "add", "-N", "tracked [1].txt"]);
    w.repo.unstage_all().unwrap();
    let status = String::from_utf8(git(at, &["status", "--porcelain", "-z"])).unwrap();
    assert_eq!(status, " M a file.txt\0 A tracked [1].txt\0?? staged.txt\0");
}

/// Replaces `from` in the hunk that holds the row `at`.
#[track_caller]
fn retype(w: &World, header: &str, from: &str, to: &str) -> git::Result<git::Discarded> {
    let patch = w.patch(false);
    let row = patch.split('\n').position(|l| l.starts_with(header)).unwrap();
    let text = hunk_text(&patch, row).unwrap().text;
    assert!(text.contains(from), "{text:?}");
    w.repo.edit_hunk(FILE, &patch, row, &text.replacen(from, to, 1))
}

#[test]
fn a_hunk_is_edited_and_brought_back() {
    let new = b"1\n2\nthree\n4\n5\n6\n7\n8\n9\n10\n11\ntwelve\n13\n";
    let w = World::new(b"1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n", new);
    #[cfg(unix)]
    let full = w.at().join(FILE);
    #[cfg(unix)]
    fs::set_permissions(&full, fs::Permissions::from_mode(0o750)).unwrap();
    let index = w.index();
    let patch = w.patch(false);
    let second = patch.split('\n').position(|l| l.starts_with("@@ -9")).unwrap();
    let shown = hunk_text(&patch, second).unwrap();
    assert_eq!((shown.first_line, shown.text.as_str()), (9, "9\n10\n11\ntwelve\n13"));
    let gone = retype(&w, "@@ -9", "twelve", "zwölf\n\n\tand more").unwrap();
    same(&w.file(), "1\n2\nthree\n4\n5\n6\n7\n8\n9\n10\n11\nzwölf\n\n\tand more\n13\n".as_bytes());
    same(&w.index(), &index);
    #[cfg(unix)]
    assert_eq!(fs::metadata(&full).unwrap().permissions().mode() & 0o777, 0o750);
    assert_eq!(w.repo.snapshots().unwrap().len(), 1);
    w.repo.undo_discard(&gone).unwrap();
    same(&w.file(), new);
    #[cfg(unix)]
    assert_eq!(fs::metadata(&full).unwrap().permissions().mode() & 0o777, 0o750);

    // Lines go too, all of them if somebody wants that.
    let row = patch.split('\n').position(|l| l.starts_with("@@ -1")).unwrap();
    w.repo.edit_hunk(FILE, &patch, row, "").unwrap();
    same(&w.file(), b"7\n8\n9\n10\n11\ntwelve\n13\n");
}

#[test]
fn editing_keeps_line_ends() {
    // Mixed ends, and none at the last line. In one hunk, lines are added in one place and changed in another.
    let w = World::with(&[("core.autocrlf", "false")], b"a\r\nb\nc\r\nd\ne", b"a\r\nb\nC\r\nd\ne");
    let gone = retype(&w, "@@", "b\nC\nd\ne", "new\nb\nC2\nd\ne2").unwrap();
    same(&w.file(), b"a\r\nnew\r\nb\nC2\r\nd\ne2");
    w.repo.undo_discard(&gone).unwrap();
    retype(&w, "@@", "d\ne", "d\ne\nf").unwrap();
    same(&w.file(), b"a\r\nb\nC\r\nd\ne\nf");

    // Git hides these from the patch.
    let w = World::with(&[("core.autocrlf", "true")], b"a\r\nb\r\n", b"a\r\nB\r\n");
    retype(&w, "@@", "B", "B2\r\nc").unwrap();
    same(&w.file(), b"a\r\nB2\r\nc\r\n");
}

#[test]
fn editing_refuses_a_file_that_changed_anywhere() {
    let w = World::new(b"a\nb\nc\n", b"a\nB\nc\n");
    let patch = w.patch(false);
    let row = rows(&patch, &["@@ -1,3 +1,3 @@"])[0];
    // The hunk is still in its place.
    let later: &[u8] = b"a\nB\nc\nd\n";
    fs::write(w.at().join(FILE), later).unwrap();
    assert!(matches!(w.repo.edit_hunk(FILE, &patch, row, "x"), Err(GitError::Changed(_))));
    same(&w.file(), later);
    fs::remove_file(w.at().join(FILE)).unwrap();
    assert!(matches!(w.repo.edit_hunk(FILE, &patch, row, "x"), Err(GitError::Changed(_))));
    assert!(!w.at().join(FILE).exists());

    let w = World::new(b"a\n", b"b\n");
    assert!(matches!(retype(&w, "@@", "b", "b"), Err(GitError::InvalidInput(_))));
    #[cfg(unix)]
    {
        let patch = w.patch(false);
        fs::remove_file(w.at().join(FILE)).unwrap();
        std::os::unix::fs::symlink("other.txt", w.at().join(FILE)).unwrap();
        assert!(w.repo.edit_hunk(FILE, &patch, 4, "x").is_err());
        same(&fs::read(w.at().join("other.txt")).unwrap(), b"other\n");
    }
}

#[test]
fn new_files_are_edited_and_odd_ones_are_not() {
    let w = World::new(b"a\n", b"a\n");
    for tracked in [false, true] {
        fs::write(w.at().join("new.txt"), "one\ntwo\n").unwrap();
        if tracked {
            git(w.at(), &["add", "-N", "new.txt"]);
        }
        let patch = w.repo.diff_file("new.txt", None, false).unwrap();
        let row = rows(&patch, &["@@ -0,0 +1,2 @@"])[0];
        w.repo.edit_hunk("new.txt", &patch, row, "one\n2").unwrap();
        same(&fs::read(w.at().join("new.txt")).unwrap(), b"one\n2\n");
    }
    for odd in [&b"a\rb\n"[..], b"\xff\xfe\n", b"bell \x07\n"] {
        fs::write(w.at().join(FILE), odd).unwrap();
        let patch = w.patch(false);
        let row = patch.split('\n').position(|l| l.starts_with("@@")).unwrap();
        assert_eq!(hunk_text(&patch, row), None, "{odd:?}");
        assert!(w.repo.edit_hunk(FILE, &patch, row, "x").is_err());
        same(&w.file(), odd);
    }
    // What the file holds isn't what git compares.
    fs::write(w.at().join(FILE), "$Id$\nx\n").unwrap();
    fs::write(w.at().join(".gitattributes"), "*.txt ident\n").unwrap();
    git(w.at(), &["add", "-A"]);
    git(w.at(), &["commit", "-qm", "ident"]);
    fs::remove_file(w.at().join(FILE)).unwrap();
    git(w.at(), &["checkout", "--", FILE]);
    let there = [&w.file()[..], b"y\n"].concat();
    fs::write(w.at().join(FILE), &there).unwrap();
    assert!(matches!(retype(&w, "@@", "y", "z"), Err(GitError::Changed(_))));
    same(&w.file(), &there);
}

/// Staging works on what is shown, and a setting says how many lines that has around a change. The app never goes below
/// one there: without any, the place of a new line can't be checked and is refused.
#[test]
fn lines_land_right_however_many_are_shown_around_them() {
    let old = b"1\n2\n3\n4\n5\n6\n";
    for context in [1, 3, 20] {
        for new in [
            &b"1\n2\nnew\n3\n4\n5\n6\n"[..],
            b"new\n1\n2\n3\n4\n5\n6\n",
            b"1\n2\n4\n5\n6\nnew\n",
            b"1\n2\n3\nx\n5\n6\n",
        ] {
            let w = World::new(old, new);
            let patch = |staged| w.repo.diff_file_with_context(FILE, None, staged, context).unwrap();
            let all = |patch: &str| -> Vec<usize> {
                let changed = |l: &str| {
                    (l.starts_with('+') || l.starts_with('-')) && !l.starts_with("+++") && !l.starts_with("---")
                };
                patch.lines().enumerate().filter(|(_, l)| changed(l)).map(|(i, _)| i).collect()
            };
            let unstaged = patch(false);
            w.repo
                .stage_lines(FILE, &unstaged, &all(&unstaged), false)
                .unwrap_or_else(|e| panic!("{context}: {e}\n{unstaged}"));
            same(&w.index(), new);
            let staged = patch(true);
            w.repo
                .stage_lines(FILE, &staged, &all(&staged), true)
                .unwrap_or_else(|e| panic!("{context}: {e}\n{staged}"));
            same(&w.index(), old);
            let unstaged = patch(false);
            w.repo
                .discard_lines(FILE, &unstaged, &all(&unstaged))
                .unwrap_or_else(|e| panic!("{context}: {e}\n{unstaged}"));
            same(&w.file(), old);
        }
    }
}
