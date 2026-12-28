// Derived from OpenAI Codex (github.com/openai/codex, commit
// f8cc658d4616a071489aa0d2d67a04b57cb20412, codex-rs/windows-sandbox-rs/src/cmd_script.rs),
// Apache License 2.0. Changes: copied from crates/windows-sandbox/src/command_line.rs, over OsStr.

//! The command line of `cmd.exe /c SCRIPT`, which the Windows launcher cannot quote like other programs.

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// The script is shell syntax, so the usual escaping would put literal backslashes before its
/// quotes. With `/s`, cmd strips exactly the outer pair. `None` for every other program.
pub(crate) fn line(program: &Path, args: &[OsString]) -> Option<OsString> {
    let [switch, script] = args else {
        return None;
    };
    let text = program.to_str()?;
    let name = text.rsplit(['/', '\\']).next()?;
    if !(name.eq_ignore_ascii_case("cmd.exe") || name.eq_ignore_ascii_case("cmd"))
        || !switch.eq_ignore_ascii_case("/c")
        || text.contains('"')
    {
        return None;
    }
    let mut line = OsString::from(format!("\"{text}\" /s /c \""));
    line.push(script);
    line.push(OsStr::new("\""));
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built(program: &str, args: &[&str]) -> Option<OsString> {
        line(Path::new(program), &args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn passes_a_cmd_script_through_unescaped() {
        assert_eq!(
            built(r"C:\Windows\System32\cmd.exe", &["/C", r#"type "a b""#]).unwrap(),
            OsString::from(r#""C:\Windows\System32\cmd.exe" /s /c "type "a b"""#)
        );
    }

    #[test]
    fn leaves_other_programs_to_the_usual_quoting() {
        assert!(built("pwsh.exe", &["/c", "x"]).is_none());
        assert!(built("cmd.exe", &["/k", "x"]).is_none());
        assert!(built("cmd.exe", &["/c", "x", "y"]).is_none());
    }
}
