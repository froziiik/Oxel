use git::{CloneOptions, Repo};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[track_caller]
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "filter.lfs.process=",
            "-c",
            "filter.lfs.clean=",
            "-c",
            "filter.lfs.smudge=",
            "-c",
            "filter.lfs.required=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-qb", "main"]);
    for (k, v) in [("user.name", "Ann"), ("user.email", "ann@oxel.dev"), ("commit.gpgsign", "false")] {
        git(dir, &["config", k, v]);
    }
}

#[test]
fn non_lfs_repo_reports_false_hint_and_zero_lfs_space() {
    let dir = TempDir::new().unwrap();
    let work = dir.path().join("plain");
    init_repo(&work);
    fs::write(work.join(".gitattributes"), "*.txt text=auto\n").unwrap();
    fs::write(work.join("hello.txt"), "hello\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "init"]);

    let repo = Repo::open(&work).unwrap();
    assert!(!repo.uses_lfs_hint());
    assert_eq!(repo.lfs_cache_space(), (0, 0));
    let space = repo.space().unwrap();
    assert_eq!(space.lfs_objects, 0);
    assert_eq!(space.lfs_bytes, 0);
    let status = repo.lfs_status().unwrap();
    assert!(!status.uses_lfs());
    assert!(status.patterns.is_empty());
    assert!(status.files.is_empty());
}

#[test]
fn inspects_patterns_pointers_and_cached_objects_across_directories() {
    let dir = TempDir::new().unwrap();
    let work = dir.path().join("lfs-repo");
    init_repo(&work);

    let oid_a = "1".repeat(64);
    let oid_b = "2".repeat(64);
    let ptr_a = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid_a}\nsize 2048\n");
    let ptr_b = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid_b}\nsize 4096\n");

    fs::write(work.join(".gitattributes"), "*.bin filter=lfs diff=lfs merge=lfs -text\n").unwrap();
    fs::create_dir_all(work.join("assets")).unwrap();
    fs::write(work.join("assets/.gitattributes"), "*.psd filter=lfs diff=lfs merge=lfs -text lockable\n").unwrap();
    fs::write(work.join("model.bin"), &ptr_a).unwrap();
    fs::write(work.join("assets/hero.psd"), &ptr_b).unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "add lfs pointers"]);

    // Put object A in `.git/lfs/objects` and replace the working-tree file with smudged bytes.
    let obj_a = work.join(format!(".git/lfs/objects/{}/{}/{}", &oid_a[..2], &oid_a[2..4], oid_a));
    fs::create_dir_all(obj_a.parent().unwrap()).unwrap();
    let payload = vec![b'X'; 2048];
    fs::write(&obj_a, &payload).unwrap();
    fs::write(work.join("model.bin"), &payload).unwrap();

    // Put object B in `.git/lfs/objects` only (working tree remains a pointer).
    let obj_b = work.join(format!(".git/lfs/objects/{}/{}/{}", &oid_b[..2], &oid_b[2..4], oid_b));
    fs::create_dir_all(obj_b.parent().unwrap()).unwrap();
    fs::write(&obj_b, vec![b'Y'; 4096]).unwrap();

    let repo = Repo::open(&work).unwrap();
    assert!(repo.uses_lfs_hint());
    assert_eq!(repo.lfs_cache_space(), (2, 6144));
    let space = repo.space().unwrap();
    assert_eq!(space.lfs_objects, 2);
    assert_eq!(space.lfs_bytes, 6144);

    let status = repo.lfs_status().unwrap();
    assert!(status.uses_lfs());
    assert_eq!(status.patterns.len(), 2);
    assert!(status.patterns.iter().any(|p| p.pattern == "*.bin" && p.source == ".gitattributes" && !p.lockable));
    assert!(status.patterns.iter().any(|p| p.pattern == "*.psd" && p.source == "assets/.gitattributes" && p.lockable));
    assert_eq!(status.cache_objects, 2);
    assert_eq!(status.cache_bytes, 6144);
    assert_eq!(status.files.len(), 2);

    let model = status.files.iter().find(|f| f.path == "model.bin").unwrap();
    assert_eq!(model.oid, oid_a);
    assert_eq!(model.size, 2048);
    assert!(model.cached);
    assert!(model.downloaded);

    let hero = status.files.iter().find(|f| f.path == "assets/hero.psd").unwrap();
    assert_eq!(hero.oid, oid_b);
    assert_eq!(hero.size, 4096);
    assert!(hero.cached);
    assert!(!hero.downloaded);

    assert_eq!(status.missing_count(), 1);
    assert_eq!(status.missing_bytes(), 4096);
    assert_eq!(status.cached_pointer_count(), 1);
    assert_eq!(status.total_bytes(), 6144);
}

#[cfg(unix)]
#[test]
fn cache_space_ignores_symlinks_inside_lfs_objects() {
    let dir = TempDir::new().unwrap();
    let work = dir.path().join("sym");
    init_repo(&work);
    let outside = dir.path().join("outside.bin");
    fs::write(&outside, vec![0u8; 9999]).unwrap();

    let objects = work.join(".git/lfs/objects/aa/bb");
    fs::create_dir_all(&objects).unwrap();
    fs::write(objects.join("real"), vec![1u8; 512]).unwrap();
    std::os::unix::fs::symlink(&outside, objects.join("link")).unwrap();

    let repo = Repo::open(&work).unwrap();
    assert_eq!(repo.lfs_cache_space(), (1, 512));
}

#[test]
fn clone_with_skip_lfs_clones_cleanly() {
    let dir = TempDir::new().unwrap();
    let origin = dir.path().join("origin");
    init_repo(&origin);
    fs::write(origin.join("README.md"), "hi\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-qm", "init"]);

    let dest = dir.path().join("clone");
    let opts = CloneOptions { skip_lfs: true, ..Default::default() };
    let repo = Repo::clone_with(&origin.to_string_lossy(), &dest, &opts, &mut |_| {}).unwrap();
    assert!(repo.path().join("README.md").is_file());
}
