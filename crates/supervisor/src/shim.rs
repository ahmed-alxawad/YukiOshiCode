//! Resolves a `.cmd` shim, as npm, pnpm or an installer writes it, to the program it starts.
//!
//! Windows cannot start a batch file without cmd.exe, and cmd.exe reads the arguments as shell
//! syntax, so a batch file is never started. Its text is read instead, and the one launch line
//! that passes `%*` on is parsed into a fixed program and fixed leading arguments. Nothing from the
//! text is run through a shell.
//!
//! Accepted launch lines, with `%~dp0` (or `%dp0%`) meaning the shim's folder:
//! - `"%~dp0\tool.exe" %*`: a native program in the shim's folder.
//! - `"%dp0%\node_modules\...\tool.exe" %*` (npm's shim for a native program).
//! - `"%_prog%" "%dp0%\node_modules\...\cli.js" %*` (npm's shim for a Node script, where `_prog` is
//!   `%dp0%\node.exe` or `node`).
//! - `"%~dp0\node.exe" "%~dp0\..\node_modules\...\cli.js" %*` or `node "%~dp0\..\...\cli.js" %*`
//!   (pnpm's shim, in its IF and ELSE branch; the first branch that resolves is used).
//!
//! A path in the text may lead to a file in the shim's folder, or, for pnpm, one folder up when the
//! path goes through a `node_modules` folder. Its folder names may not hold shell characters. A
//! target or a Node.js found on PATH inside the project folder or the working folder is refused.

use std::path::{Path, PathBuf};

/// The program to start, and the arguments that come before the caller's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// The folders a shim may never lead into, and the way to find `node` on PATH.
pub struct Guard<'a> {
    pub project: &'a Path,
    pub cwd: &'a Path,
    pub find_node: &'a dyn Fn() -> Option<PathBuf>,
}

/// Characters that cmd.exe or a shell would read, and control characters.
const SHELL_CHARS: &str = "%&|<>^!();'\"`*$?:";

/// Whether the file is a batch file that Windows would run through cmd.exe (shared resolver).
pub use yukioshi_agent_resolve::is_batch_file;

/// Parses the text of the shim at `shim`. Errors name the file and what to do about it.
pub fn resolve_shim(shim: &Path, text: &str, guard: &Guard) -> Result<Resolved, String> {
    let who = shim.display();
    let dir = shim
        .parent()
        .filter(|dir| dir.is_absolute())
        .ok_or_else(|| format!("{who}: the shim is not in an absolute folder"))?;
    if is_inside(shim, guard.project) || is_inside(shim, guard.cwd) {
        return Err(format!(
            "{who}: the shim is in the project folder or the current folder, which is never used; \
             install the agent in a folder outside them"
        ));
    }
    let lines: Vec<&str> = text.lines().filter(|line| line.contains("%*")).collect();
    if lines.is_empty() {
        return Err(format!(
            "{who}: no launch line that passes %* on was found, so the format is unknown; \
             start the agent's native .exe, or reinstall it with its native installer"
        ));
    }
    let mut first_error = None;
    for line in lines {
        match launch_line(line, dir, text, guard) {
            Ok(resolved) => return Ok(resolved),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    let error = first_error.unwrap_or_default();
    Err(format!("{who}: {error}"))
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Quoted(String),
    Bare(String),
}

fn launch_line(line: &str, dir: &Path, text: &str, guard: &Guard) -> Result<Resolved, String> {
    // Only the last command after `&` starts the program; the parts before it are cmd.exe's own.
    let segment = line.rsplit('&').next().unwrap_or(line).trim();
    let tokens = tokenize(segment)?;
    match tokens.as_slice() {
        [Token::Quoted(target), Token::Bare(args)] if args == "%*" => {
            let file = tree_path(target, dir, guard)?;
            if !has_extension(&file, "exe") {
                return Err(format!("`{target}` is not an .exe file"));
            }
            require_file(&file)?;
            Ok(Resolved { program: file, args: Vec::new() })
        }
        [runner, Token::Quoted(script), Token::Bare(args)] if args == "%*" => {
            let script_path = tree_path(script, dir, guard)?;
            if !has_extension(&script_path, "js") {
                return Err(format!("`{script}` is not a .js file"));
            }
            require_file(&script_path)?;
            let node = node_program(runner, dir, text, guard)?;
            Ok(Resolved { program: node, args: vec![script_path.display().to_string()] })
        }
        _ => Err(format!(
            "the launch line `{segment}` is not a form this launcher knows; start the agent's \
             native .exe, or reinstall it with npm or pnpm"
        )),
    }
}

/// The Node.js that starts a script: the `node.exe` beside the shim when it exists, else `node` on
/// PATH. Never a copy in the project or the working folder.
fn node_program(runner: &Token, dir: &Path, text: &str, guard: &Guard) -> Result<PathBuf, String> {
    let beside = dir.join("node.exe");
    match runner {
        Token::Quoted(name) if name == "%_prog%" => {
            if !text.to_ascii_lowercase().contains("set \"_prog=") {
                return Err("the shim uses %_prog% without setting it".to_owned());
            }
            if beside.is_file() { Ok(beside) } else { node_on_path(guard) }
        }
        Token::Quoted(name) => {
            let file = tree_path(name, dir, guard)?;
            if !file.file_name().is_some_and(|n| n.eq_ignore_ascii_case("node.exe")) {
                return Err(format!("`{name}` is not node.exe"));
            }
            require_file(&file)?;
            Ok(file)
        }
        Token::Bare(name)
            if name.eq_ignore_ascii_case("node") || name.eq_ignore_ascii_case("node.exe") =>
        {
            node_on_path(guard)
        }
        Token::Bare(name) => Err(format!("`{name}` is not a known program")),
    }
}

fn node_on_path(guard: &Guard) -> Result<PathBuf, String> {
    let node = (guard.find_node)().ok_or_else(|| {
        "node.exe is not next to the shim and not on PATH; install Node.js, then start again"
            .to_owned()
    })?;
    if !node.is_absolute() || is_inside(&node, guard.project) || is_inside(&node, guard.cwd) {
        return Err(format!(
            "the node.exe on PATH ({}) is in the project folder or the current folder; \
             install Node.js outside them",
            node.display()
        ));
    }
    require_file(&node)?;
    Ok(node)
}

/// Splits a launch line into quoted strings and bare words. Anything else is an error.
fn tokenize(segment: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut rest = segment.trim_start();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('"') {
            let end = after
                .find('"')
                .ok_or_else(|| format!("`{segment}` has a quote that is never closed"))?;
            tokens.push(Token::Quoted(after[..end].to_owned()));
            rest = after[end + 1..].trim_start();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            tokens.push(Token::Bare(rest[..end].to_owned()));
            rest = rest[end..].trim_start();
        }
    }
    Ok(tokens)
}

/// The file that a quoted `%~dp0\...` path names, normalized without touching the disk.
fn tree_path(quoted: &str, dir: &Path, guard: &Guard) -> Result<PathBuf, String> {
    let rest = ["%~dp0", "%dp0%"]
        .iter()
        .find_map(|prefix| {
            quoted
                .get(..prefix.len())
                .filter(|head| head.eq_ignore_ascii_case(prefix))
                .map(|_| &quoted[prefix.len()..])
        })
        .ok_or_else(|| {
            format!("`{quoted}` does not start with %~dp0, so it is not in the shim's folder")
        })?;
    let rest = rest
        .strip_prefix('\\')
        .or_else(|| rest.strip_prefix('/'))
        .ok_or_else(|| format!("`{quoted}` does not name a file below the shim's folder"))?;

    let mut path = dir.to_path_buf();
    for part in rest.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            name if name.chars().any(|c| SHELL_CHARS.contains(c) || c.is_control()) => {
                return Err(format!("`{quoted}` has a character that a shell reads"));
            }
            name => path.push(name),
        }
    }

    // pnpm's `%~dp0\..\` reaches one folder up, and only through a node_modules folder there.
    let parent = dir.parent();
    let in_shim_tree = is_inside(&path, dir);
    let in_parent_tree = parent.is_some_and(|parent| {
        is_inside(&path, parent)
            && path.strip_prefix(parent).is_ok_and(|tail| {
                tail.components().any(|c| c.as_os_str().eq_ignore_ascii_case("node_modules"))
            })
    });
    if !in_shim_tree && !in_parent_tree {
        return Err(format!("`{quoted}` leads outside the shim's folder tree"));
    }
    if is_inside(&path, guard.project) || is_inside(&path, guard.cwd) {
        return Err(format!("`{quoted}` is in the project folder or the current folder"));
    }
    Ok(path)
}

fn require_file(path: &Path) -> Result<(), String> {
    if path.is_absolute() && path.is_file() {
        Ok(())
    } else {
        Err(format!(
            "{} does not exist; reinstall the agent so that its files are present",
            path.display()
        ))
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

/// Whether `path` is `root` or below it, compared component by component without case.
fn is_inside(path: &Path, root: &Path) -> bool {
    let parts = |p: &Path| -> Vec<String> {
        p.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect()
    };
    let (path, root) = (parts(path), parts(root));
    !root.is_empty() && path.len() >= root.len() && path[..root.len()] == root[..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const NPM_CLAUDE: &str = include_str!("../tests/fixtures/shim/npm-claude.cmd");
    const NPM_NATIVE: &str = include_str!("../tests/fixtures/shim/npm-native.cmd");
    const PNPM_CODEX: &str = include_str!("../tests/fixtures/shim/pnpm-codex.cmd");
    const NATIVE_CLAUDE: &str = include_str!("../tests/fixtures/shim/native-claude.cmd");

    struct Layout {
        _root: tempfile::TempDir,
        base: PathBuf,
        project: PathBuf,
        cwd: PathBuf,
    }

    fn layout() -> Layout {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("install");
        let project = root.path().join("project");
        let cwd = root.path().join("cwd");
        for dir in [&base, &project, &cwd] {
            fs::create_dir_all(dir).unwrap();
        }
        Layout { _root: root, base, project, cwd }
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    /// A path written with `/` separators, built from its parts so that the text of the path
    /// matches what the shim reads on every system: `\\` on Windows, `/` elsewhere.
    fn joined(base: &Path, relative: &str) -> PathBuf {
        relative.split('/').fold(base.to_path_buf(), |path, part| path.join(part))
    }

    fn resolve(
        layout: &Layout,
        shim: &Path,
        text: &str,
        node: Option<PathBuf>,
    ) -> Result<Resolved, String> {
        let find = move || node.clone();
        let guard = Guard { project: &layout.project, cwd: &layout.cwd, find_node: &find };
        resolve_shim(shim, text, &guard)
    }

    #[test]
    fn an_npm_script_shim_runs_node_beside_it_with_the_script() {
        let l = layout();
        let shim = l.base.join("claude.cmd");
        let script = joined(&l.base, "node_modules/@anthropic-ai/claude-code/cli.js");
        touch(&script);
        touch(&l.base.join("node.exe"));
        let got = resolve(&l, &shim, NPM_CLAUDE, None).unwrap();
        assert_eq!(got.program, l.base.join("node.exe"));
        assert_eq!(got.args, vec![script.display().to_string()]);
    }

    #[test]
    fn an_npm_script_shim_uses_node_on_path_when_none_is_beside_it() {
        let l = layout();
        let shim = l.base.join("claude.cmd");
        touch(&l.base.join("node_modules/@anthropic-ai/claude-code/cli.js"));
        let node = l.base.parent().unwrap().join("nodejs/node.exe");
        touch(&node);
        let got = resolve(&l, &shim, NPM_CLAUDE, Some(node.clone())).unwrap();
        assert_eq!(got.program, node);
    }

    #[test]
    fn an_npm_native_shim_runs_the_exe_with_no_arguments() {
        let l = layout();
        let exe = l.base.join("node_modules/@scope/tool/bin/tool.exe");
        touch(&exe);
        let got = resolve(&l, &l.base.join("tool.cmd"), NPM_NATIVE, None).unwrap();
        assert_eq!(got, Resolved { program: exe, args: Vec::new() });
    }

    #[test]
    fn a_pnpm_shim_reaches_one_folder_up_through_node_modules() {
        let l = layout();
        let home = l.base.join("pnpm");
        let shim = home.join("bin/codex.cmd");
        let script = joined(&home, "node_modules/@openai/codex/bin/codex.js");
        touch(&script);
        let node = home.join("bin/node.exe");
        touch(&node);
        let got = resolve(&l, &shim, PNPM_CODEX, None).unwrap();
        assert_eq!(got, Resolved { program: node, args: vec![script.display().to_string()] });
    }

    #[test]
    fn a_pnpm_shim_without_node_beside_it_uses_node_on_path() {
        let l = layout();
        let home = l.base.join("pnpm");
        let shim = home.join("bin/codex.cmd");
        let script = joined(&home, "node_modules/@openai/codex/bin/codex.js");
        touch(&script);
        let node = l.base.join("nodejs/node.exe");
        touch(&node);
        let got = resolve(&l, &shim, PNPM_CODEX, Some(node.clone())).unwrap();
        assert_eq!(got, Resolved { program: node, args: vec![script.display().to_string()] });
    }

    #[test]
    fn a_native_install_shim_runs_its_exe() {
        let l = layout();
        let exe = l.base.join("claude.exe");
        touch(&exe);
        let got = resolve(&l, &l.base.join("claude.cmd"), NATIVE_CLAUDE, None).unwrap();
        assert_eq!(got, Resolved { program: exe, args: Vec::new() });
    }

    #[test]
    fn a_shim_in_the_project_or_working_folder_is_refused() {
        let l = layout();
        let text = NATIVE_CLAUDE;
        touch(&l.project.join("claude.exe"));
        let in_project = resolve(&l, &l.project.join("claude.cmd"), text, None).unwrap_err();
        assert!(in_project.contains("claude.cmd"), "{in_project}");
        let in_cwd = resolve(&l, &l.cwd.join("claude.cmd"), text, None).unwrap_err();
        assert!(in_cwd.contains("claude.cmd"), "{in_cwd}");
    }

    #[test]
    fn a_target_in_the_project_folder_is_refused() {
        // The project is inside the shim's one-folder-up tree here, so only the project check refuses it.
        let l = layout();
        let home = l.base.join("pnpm");
        let project = home.join("project");
        let target = project.join("node_modules/evil/cli.js");
        touch(&target);
        let text = PNPM_CODEX.replace(
            "..\\node_modules\\@openai\\codex\\bin\\codex.js",
            "..\\project\\node_modules\\evil\\cli.js",
        );
        let find = || None;
        let guard = Guard { project: &project, cwd: &l.cwd, find_node: &find };
        let error = resolve_shim(&home.join("bin/codex.cmd"), &text, &guard).unwrap_err();
        assert!(error.contains("project folder"), "{error}");
    }

    #[test]
    fn a_target_outside_the_shim_tree_is_refused() {
        let l = layout();
        touch(&l.base.join("outside/tool.exe"));
        let text = "\"%~dp0\\..\\..\\..\\outside\\tool.exe\" %*";
        let error = resolve(&l, &l.base.join("bin/tool.cmd"), text, None).unwrap_err();
        assert!(error.contains("outside"), "{error}");
    }

    #[test]
    fn a_target_that_does_not_exist_is_reported_with_the_path() {
        let l = layout();
        let error = resolve(&l, &l.base.join("claude.cmd"), NATIVE_CLAUDE, None).unwrap_err();
        assert!(error.contains("claude.exe") && error.contains("reinstall"), "{error}");
    }

    #[test]
    fn an_unknown_format_is_a_clear_error() {
        let l = layout();
        let error = resolve(&l, &l.base.join("claude.cmd"), "@echo hello\r\n", None).unwrap_err();
        assert!(error.contains("claude.cmd") && error.contains("native"), "{error}");
    }

    #[test]
    fn shell_metacharacters_in_the_target_are_refused() {
        let l = layout();
        for text in [
            "\"%~dp0\\a^b.exe\" %*",
            "\"%~dp0\\%USERNAME%.exe\" %*",
            "\"%~dp0\\a&calc.exe\" %*",
            "\"%~dp0\\a|b.exe\" %*",
            "\"%~dp0\\a;b.exe\" %*",
        ] {
            let error = resolve(&l, &l.base.join("claude.cmd"), text, None).unwrap_err();
            assert!(error.contains("claude.cmd"), "{text}: {error}");
        }
    }

    #[test]
    fn a_line_with_an_unclosed_quote_is_refused() {
        let l = layout();
        let error =
            resolve(&l, &l.base.join("claude.cmd"), "\"%~dp0\\claude.exe %*", None).unwrap_err();
        assert!(error.contains("never closed"), "{error}");
    }

    #[test]
    fn a_node_on_path_inside_the_project_is_refused() {
        let l = layout();
        touch(&l.base.join("node_modules/@anthropic-ai/claude-code/cli.js"));
        let node = l.project.join("node.exe");
        touch(&node);
        let error = resolve(&l, &l.base.join("claude.cmd"), NPM_CLAUDE, Some(node)).unwrap_err();
        assert!(error.contains("project folder"), "{error}");
    }

    #[test]
    fn batch_files_are_recognized_by_extension() {
        assert!(is_batch_file(Path::new(r"C:\x\claude.CMD")));
        assert!(is_batch_file(Path::new("a.bat")));
        assert!(!is_batch_file(Path::new("claude.exe")));
    }

    #[test]
    fn a_batch_name_with_a_trailing_dot_space_or_stream_is_refused_as_batch() {
        assert!(is_batch_file(Path::new("claude.cmd.")));
        assert!(is_batch_file(Path::new("claude.cmd ")));
        assert!(is_batch_file(Path::new("claude.cmd::$DATA")));
        assert!(is_batch_file(Path::new("claude.bat.")));
    }
}
