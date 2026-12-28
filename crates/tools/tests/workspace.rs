//! No path may leave the project without an approval, whatever its spelling.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use yukioshi_tools::workspace::{authorize_read, contains, normalize, relative, windows_path};
use yukioshi_tools::{Ask, Context, Denied, Host, Permissions, Workspace};

struct Protect;
impl Host for Protect {
    fn protected_reason(&self, judged: &Path) -> Option<String> {
        judged.components().any(|part| part.as_os_str() == "secret").then(|| "protected".to_owned())
    }
    fn write_refusal(&self, _: &Path) -> Option<String> {
        None
    }
}

#[derive(Default)]
struct Deny(RefCell<Vec<Ask>>);
impl Permissions for Deny {
    fn assert(&self, ask: &Ask) -> Result<(), Denied> {
        self.0.borrow_mut().push(ask.clone());
        if ask.action == "external_directory" {
            return Err(Denied { message: "denied".to_owned() });
        }
        Ok(())
    }
    fn allows(&self, _: &Ask) -> bool {
        false
    }
}

fn project() -> (tempfile::TempDir, Workspace) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let cwd = root.join("project");
    std::fs::create_dir_all(cwd.join("src")).unwrap();
    std::fs::create_dir_all(root.join("outside")).unwrap();
    std::fs::write(root.join("outside/data.txt"), "made up").unwrap();
    let workspace = Workspace {
        cwd: cwd.clone(),
        location: cwd.clone(),
        worktree: cwd,
        home: root.join("home"),
    };
    (temp, workspace)
}

#[test]
fn inside_needs_no_folder_approval() {
    let (_temp, workspace) = project();
    let target = workspace.resolve("src/../src/a.rs", None, &Protect).unwrap();
    assert_eq!(target.resource, "src/a.rs");
    assert!(target.external.is_none());
    assert_eq!(workspace.resolve(".", None, &Protect).unwrap().resource, ".");
}

#[test]
fn leaving_by_text_needs_approval() {
    let (_temp, workspace) = project();
    for input in ["../outside/data.txt", "src/../../outside/data.txt", "~/data.txt", "/etc/hosts"] {
        let target = workspace.resolve(input, None, &Protect).unwrap();
        assert!(target.external.is_some(), "{input}");
    }
    // A sibling whose name only starts like the project is outside it.
    let sibling = workspace.cwd.with_file_name("project-other");
    assert!(
        workspace.resolve(sibling.to_str().unwrap(), None, &Protect).unwrap().external.is_some()
    );
}

#[cfg(unix)]
#[test]
fn leaving_by_link_needs_approval() {
    use std::os::unix::fs::symlink;
    let (_temp, workspace) = project();
    let outside = workspace.cwd.with_file_name("outside");
    symlink(&outside, workspace.cwd.join("door")).unwrap();
    symlink(outside.join("not-yet.txt"), workspace.cwd.join("dangling")).unwrap();
    symlink("../outside", workspace.cwd.join("relative")).unwrap();
    for input in ["door/data.txt", "door/new/deep.txt", "dangling", "relative/data.txt"] {
        let external = workspace.resolve(input, None, &Protect).unwrap().external;
        let external = external.unwrap_or_else(|| panic!("{input} left without approval"));
        assert!(contains(&outside, &external.directory), "{input}");
    }
}

#[cfg(unix)]
#[test]
fn link_loops_and_protected_targets_are_refused() {
    use std::os::unix::fs::symlink;
    let (_temp, workspace) = project();
    symlink("b", workspace.cwd.join("a")).unwrap();
    symlink("a", workspace.cwd.join("b")).unwrap();
    assert!(workspace.resolve("a", None, &Protect).unwrap_err().message.contains("link loop"));
    std::fs::create_dir(workspace.cwd.join("secret")).unwrap();
    symlink("secret", workspace.cwd.join("innocent")).unwrap();
    assert_eq!(workspace.resolve("innocent/key", None, &Protect).unwrap_err().message, "protected");
    assert_eq!(workspace.resolve("secret/key", None, &Protect).unwrap_err().message, "protected");
}

#[test]
fn a_denied_folder_stops_the_read_before_the_read_question() {
    let (_temp, workspace) = project();
    let permissions = Deny::default();
    let context = Context { workspace: &workspace, permissions: &permissions, host: &Protect };
    assert!(authorize_read(&context, "../outside/data.txt", None).is_err());
    assert_eq!(permissions.0.borrow().len(), 1);
}

#[test]
fn windows_spellings_of_a_drive() {
    assert_eq!(windows_path("/c/Users/x"), "C:/Users/x");
    assert_eq!(windows_path("/c:/x"), "C:/x");
    assert_eq!(windows_path("/cygdrive/d/x"), "D:/x");
    assert_eq!(windows_path("/mnt/e"), "E:/");
    assert_eq!(windows_path("/code/x"), "/code/x");
    assert_eq!(windows_path("relative/x"), "relative/x");
}

#[test]
fn lexical_paths() {
    assert_eq!(normalize(Path::new("/a/./b/../../../c")), PathBuf::from("/c"));
    assert_eq!(relative(Path::new("/a/b"), Path::new("/a/c/d")), PathBuf::from("../c/d"));
}
