use super::instructions::{MAX_FILE_BYTES, MAX_TOTAL_BYTES, byte_budget, load_from};
use super::*;
use boxxy_models::ModelProvider;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct Home {
    _tmp: TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap().join("home");
        fs::create_dir(&path).unwrap();
        Self { _tmp: tmp, path }
    }

    fn write(&self, rel: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let path = self.path.join(rel);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn load(&self, rel: &str) -> Option<ProjectInstructions> {
        self.load_with(rel, MAX_TOTAL_BYTES, &[])
    }

    fn load_with(&self, rel: &str, budget: usize, rules: &[String]) -> Option<ProjectInstructions> {
        load_from(&self.path.join(rel), Some(&self.path), budget, rules)
    }
}

fn texts(found: &ProjectInstructions) -> Vec<&str> {
    found.files.iter().map(|f| f.text.as_str()).collect()
}

#[test]
fn root_is_the_nearest_git_folder_or_file() {
    let home = Home::new();
    home.dir("repo/.git");
    let deep = home.dir("repo/a/b");
    home.write("repo/tree/.git", "gitdir: elsewhere");
    let worktree = home.dir("repo/tree/src");
    let plain = home.dir("notes/today");

    let root = |cwd: &Path| find_project_root(cwd, Some(&home.path));
    assert_eq!(root(&deep), Some(home.path.join("repo")));
    assert_eq!(root(&worktree), Some(home.path.join("repo/tree")));
    assert_eq!(root(&plain), Some(plain.clone()));
}

#[test]
fn home_and_everything_above_it_is_never_a_project() {
    let home = Home::new();
    home.dir(".git");
    home.write("AGENTS.md", "home rules");
    let sub = home.dir("sub");

    assert_eq!(find_project_root(&home.path, Some(&home.path)), None);
    assert_eq!(
        find_project_root(home.path.parent().unwrap(), Some(&home.path)),
        None
    );
    assert_eq!(find_project_root(Path::new("/"), None), None);
    assert_eq!(find_project_root(&sub, Some(&home.path)), Some(sub));
    assert_eq!(home.load("sub"), None);
}

#[test]
fn files_are_ordered_from_the_root_to_the_current_folder() {
    let home = Home::new();
    home.dir("repo/.git");
    home.write("AGENTS.md", "outside");
    home.write("repo/AGENTS.md", "root rules");
    home.write("repo/crates/ui/AGENTS.md", "ui rules");
    home.write("repo/crates/db/AGENTS.md", "db rules");
    home.dir("repo/crates/ui/src");

    let found = home.load("repo/crates/ui/src").unwrap();
    assert_eq!(texts(&found), ["root rules", "ui rules"]);

    let prompt = found.render();
    let root_path = home.path.join("repo/AGENTS.md");
    assert!(prompt.starts_with("[PROJECT INSTRUCTIONS]"));
    assert!(prompt.contains(&format!("--- BEGIN {} ---", root_path.display())));
    assert!(prompt.find("root rules") < prompt.find("ui rules"));
}

#[test]
fn a_subfolder_without_its_own_file_gives_the_same_result() {
    let home = Home::new();
    home.dir("repo/.git");
    home.dir("repo/src");
    home.write("repo/AGENTS.md", "root rules");
    assert_eq!(home.load("repo"), home.load("repo/src"));
}

#[test]
fn other_rule_files_and_empty_files_are_ignored() {
    let home = Home::new();
    home.dir("repo/.git");
    home.write("repo/CLAUDE.md", "claude rules");
    home.write("repo/AGENTS.md", " \n");
    assert_eq!(home.load("repo"), None);
}

#[test]
fn a_link_to_a_protected_file_is_ignored() {
    let home = Home::new();
    let secret = home.write("vault/key", "SECRET");
    home.dir("repo/.git");
    std::os::unix::fs::symlink(&secret, home.path.join("repo/AGENTS.md")).unwrap();

    assert!(home.load("repo").is_some());
    let rules = ["vault".to_string()];
    assert_eq!(home.load_with("repo", MAX_TOTAL_BYTES, &rules), None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_link_to_the_process_environment_is_ignored() {
    let home = Home::new();
    home.dir("repo");
    std::os::unix::fs::symlink("/proc/self/environ", home.path.join("repo/AGENTS.md")).unwrap();
    assert_eq!(home.load("repo"), None);
}

#[test]
fn text_that_is_not_utf8_is_ignored() {
    let home = Home::new();
    home.write("repo/AGENTS.md", b"rules \xff\xfe");
    assert_eq!(home.load("repo"), None);
}

#[test]
fn a_long_file_is_cut_after_a_whole_line_and_says_where_to_continue() {
    let home = Home::new();
    let line = "é".repeat(50) + "\n";
    home.write(
        "repo/AGENTS.md",
        line.repeat(MAX_FILE_BYTES / line.len() + 5),
    );

    let found = home.load("repo").unwrap();
    let file = &found.files[0];
    let lines = MAX_FILE_BYTES / line.len();
    assert!(file.truncated);
    assert_eq!(file.text, line.repeat(lines));
    assert!(
        found
            .render()
            .contains(&format!("from line {} of", lines + 1))
    );
}

#[test]
fn a_long_file_without_line_breaks_is_cut_between_characters() {
    let home = Home::new();
    home.write(
        "repo/AGENTS.md",
        "x".to_string() + &"é".repeat(MAX_FILE_BYTES),
    );
    let found = home.load("repo").unwrap();
    assert!(found.files[0].truncated);
    assert_eq!(found.files[0].text.len(), MAX_FILE_BYTES - 1);
}

#[test]
fn the_deepest_file_keeps_its_space_when_the_total_is_too_long() {
    let home = Home::new();
    home.dir("repo/.git");
    home.write("repo/AGENTS.md", "root 1\nroot 2\n");
    home.write("repo/ui/AGENTS.md", "ui rules\n");

    let found = home.load_with("repo/ui", 17, &[]).unwrap();
    assert_eq!(texts(&found), ["root 1\n", "ui rules\n"]);
    assert!(found.files[0].truncated && !found.files[1].truncated);
}

#[test]
fn small_models_get_a_smaller_budget() {
    assert_eq!(byte_budget(None, &[]), MAX_TOTAL_BYTES);
    let local = ModelProvider::LlamaCpp("some-unknown-model".to_string());
    assert_eq!(byte_budget(Some(&local), &[]), 25_600);
    let ollama = ModelProvider::Ollama("some-unknown-model".to_string());
    assert_eq!(byte_budget(Some(&ollama), &[]), 26_200);
}
