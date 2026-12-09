#![cfg(unix)]

use std::{collections::BTreeSet, fs, os::unix::fs::symlink, path::Path, process::Command};

use felan_tui_editor::{AutocompleteIo, CancellationToken, FileSearch, RealAutocompleteIo};

fn tree() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(".git/HEAD", "ref: refs/heads/main\n");
    write(".git/objects/pack", "");
    write(".gitignore", "ignored/\n*.tmp\n");
    write(".fdignore", "skipped.txt\n");
    write(".hidden/inner.txt", "");
    write(".dotfile", "");
    write("README.md", "");
    write("src/main.rs", "");
    write("src/Deep/Mod.rs", "");
    write("ignored/secret.txt", "");
    write("scratch.tmp", "");
    write("skipped.txt", "");
    symlink("src", root.path().join("link")).unwrap();
    symlink("nowhere", root.path().join("broken")).unwrap();
    root
}

fn search(root: &Path, shallow: bool, pattern: &str, full_path: bool) -> FileSearch {
    FileSearch {
        directory: root.to_str().unwrap().into(),
        shallow,
        pattern: pattern.into(),
        full_path,
    }
}

fn native(search: FileSearch, cancel: CancellationToken) -> BTreeSet<String> {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(RealAutocompleteIo.find_files(search, cancel))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|path| (*path).to_owned()).collect()
}

const SEARCHES: [(bool, &str, bool); 9] = [
    (false, "", false),
    (true, "", false),
    (false, "mod", false),
    (false, "Mod", false),
    (false, "MOD", false),
    (false, r"\.rs", false),
    (false, r"Deep[\\/]", true),
    (false, r"src[\\/]main", true),
    (true, "src", false),
];

#[test]
fn lists_files_and_directories_with_the_filters_of_fd() {
    let root = tree();
    let run = |shallow, pattern, full_path| {
        native(
            search(root.path(), shallow, pattern, full_path),
            CancellationToken::new(),
        )
    };
    assert_eq!(
        run(false, "", false),
        set(&[
            ".dotfile",
            ".fdignore",
            ".gitignore",
            ".hidden/",
            ".hidden/inner.txt",
            "README.md",
            "link/",
            "link/Deep/",
            "link/Deep/Mod.rs",
            "link/main.rs",
            "src/",
            "src/Deep/",
            "src/Deep/Mod.rs",
            "src/main.rs",
        ])
    );
    assert_eq!(
        run(true, "", false),
        set(&[
            ".dotfile",
            ".fdignore",
            ".gitignore",
            ".hidden/",
            "README.md",
            "link/",
            "src/"
        ])
    );
    let modules = set(&["link/Deep/Mod.rs", "src/Deep/Mod.rs"]);
    assert_eq!(run(false, "mod", false), modules);
    assert_eq!(run(false, "Mod", false), modules);
    assert_eq!(run(false, "MOD", false), set(&[]));
    assert_eq!(run(false, r"Deep[\\/]", true), modules);
}

#[test]
fn stops_at_one_hundred_results_and_on_cancellation() {
    let root = tempfile::tempdir().unwrap();
    for index in 0..150 {
        fs::write(root.path().join(format!("file-{index}.txt")), "").unwrap();
    }
    let all = search(root.path(), false, "", false);
    assert_eq!(native(all.clone(), CancellationToken::new()).len(), 100);
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(native(all, cancel).is_empty());
}

#[test]
#[ignore = "runs fd: set FELAN_TEST_FD to its path"]
fn lists_what_fd_lists() {
    let fd = std::env::var("FELAN_TEST_FD").expect("FELAN_TEST_FD");
    let root = tree();
    for (shallow, pattern, full_path) in SEARCHES {
        let mut command = Command::new(&fd);
        command.args(["--base-directory", root.path().to_str().unwrap()]);
        command.args(["--max-results", "100", "--type", "f", "--type", "d"]);
        command.args(["--follow", "--hidden", "--exclude", ".git"]);
        command.args(["--exclude", ".git/*", "--exclude", ".git/**"]);
        if shallow {
            command.args(["--max-depth", "1"]);
        }
        if full_path {
            command.arg("--full-path");
        }
        if !pattern.is_empty() {
            command.args(["--", pattern]);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let expected: BTreeSet<String> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| line.strip_prefix("./").unwrap_or(line).to_owned())
            .collect();
        assert_eq!(
            native(
                search(root.path(), shallow, pattern, full_path),
                CancellationToken::new()
            ),
            expected,
            "shallow {shallow}, pattern {pattern:?}, full path {full_path}"
        );
    }
}
