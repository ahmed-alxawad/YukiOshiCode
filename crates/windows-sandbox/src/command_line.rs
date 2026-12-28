// Derived from OpenAI Codex (github.com/openai/codex, commit
// f8cc658d4616a071489aa0d2d67a04b57cb20412, codex-rs/windows-sandbox-rs/src/winutil.rs and
// cmd_script.rs), Apache License 2.0. Changes: joined into one file, batch files are refused,
// and a NUL character is an error.

//! Builds the one command line string that Windows passes to a new process.

// Only the Windows launcher calls this; it is built everywhere so that its tests run everywhere.
#![cfg_attr(not(windows), allow(dead_code))]

use anyhow::Result;
use anyhow::ensure;

pub fn build(argv: &[String]) -> Result<String> {
    ensure!(!argv.iter().any(|arg| arg.contains('\0')), "an argument contains a NUL character");
    let program = argv.first().map(String::as_str).unwrap_or_default();
    // Windows runs batch files through cmd.exe, which reads the arguments as shell syntax.
    let name = program.trim_end_matches([' ', '.']).to_ascii_lowercase();
    ensure!(
        !name.ends_with(".bat") && !name.ends_with(".cmd"),
        "batch files cannot be started safely; run them as: cmd.exe /c \"<script>\""
    );
    Ok(cmd_script(argv)
        .unwrap_or_else(|| argv.iter().map(|arg| quote(arg)).collect::<Vec<_>>().join(" ")))
}

/// `cmd.exe /c SCRIPT`: the script is shell syntax, so the usual escaping would put literal
/// backslashes before its quotes. With `/s`, cmd strips exactly the outer pair.
fn cmd_script(argv: &[String]) -> Option<String> {
    let [program, switch, script] = argv else {
        return None;
    };
    let name = program.rsplit(['/', '\\']).next()?;
    if !(name.eq_ignore_ascii_case("cmd.exe") || name.eq_ignore_ascii_case("cmd"))
        || !switch.eq_ignore_ascii_case("/c")
        || program.contains('"')
    {
        return None;
    }
    Some(format!(r#""{program}" /s /c "{script}""#))
}

fn quote(arg: &str) -> String {
    let needs_quotes =
        arg.is_empty() || arg.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"'));
    if !needs_quotes {
        return arg.to_string();
    }

    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                quoted.push(ch);
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built(argv: &[&str]) -> Result<String> {
        build(&argv.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(
            built(&["pwsh.exe", "-Command", "Write-Output \"hello world\"", "", r"a b\"]).unwrap(),
            r#"pwsh.exe -Command "Write-Output \"hello world\"" "" "a b\\""#
        );
    }

    #[test]
    fn passes_a_cmd_script_through_unescaped() {
        assert_eq!(
            built(&["cmd.exe", "/c", r#""C:\Program Files\a.exe" -x"#]).unwrap(),
            r#""cmd.exe" /s /c ""C:\Program Files\a.exe" -x""#
        );
    }

    #[test]
    fn refuses_batch_files_and_nul() {
        for program in ["a.bat", r"C:\x\A.CMD", "a.cmd. "] {
            assert!(built(&[program]).is_err(), "{program}");
        }
        assert!(built(&["a.exe", "x\0y"]).is_err());
    }
}
