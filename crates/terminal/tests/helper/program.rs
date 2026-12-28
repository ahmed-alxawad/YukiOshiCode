//! A small program for the Windows end-to-end tests: it prints what a test waits for, echoes
//! what it types, reports its console size, and ends with a chosen exit code.

use std::{
    env,
    io::{self, BufRead, Write},
    process::{Command, ExitCode},
    thread,
    time::Duration,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["ready-echo"] => echo_lines(),
        ["ready-status"] => echo_status(),
        ["size"] => report_size(),
        ["exit", code] => exit_with(code),
        ["long", bytes] => print_long(bytes),
        ["sleep"] => sleep_a_minute(),
        ["spawn-child", pid_file] => spawn_child(pid_file),
        ["connect", pipe] => connect(pipe),
        _ => {
            eprintln!(
                "usage: yukioshi-terminal-helper ready-echo | ready-status | size | exit <code> | long <bytes> | sleep | spawn-child <pid-file> | connect <pipe>"
            );
            ExitCode::from(2)
        }
    }
}

/// Opens a terminal's pipe and ends at once: 0 when it may connect, 3 when the system refuses
/// (access denied, as for a low-integrity program), 4 for any other error.
fn connect(pipe: &str) -> ExitCode {
    match std::fs::OpenOptions::new().read(true).write(true).open(pipe) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) if error.raw_os_error() == Some(5) => ExitCode::from(3),
        Err(_) => ExitCode::from(4),
    }
}

/// For each line typed, sends OSC 7501 with that state, as a program reports its own status.
fn echo_status() -> ExitCode {
    println!("READY");
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        print!("\x1b]7501;state={}\x1b\\", line.trim_end());
        io::stdout().flush().ok();
    }
    ExitCode::SUCCESS
}

fn echo_lines() -> ExitCode {
    println!("READY");
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        println!("GOT {}", line.trim_end());
    }
    ExitCode::SUCCESS
}

/// Prints the console size whenever it changes, as a program that redraws on resize would.
fn report_size() -> ExitCode {
    println!("READY");
    let mut last = None;
    for _ in 0..600 {
        let size = console_size();
        if size.is_some() && size != last {
            if let Some((cols, rows)) = size {
                println!("SIZE {cols} {rows}");
            }
            last = size;
            io::stdout().flush().ok();
        }
        thread::sleep(Duration::from_millis(50));
    }
    ExitCode::SUCCESS
}

fn exit_with(code: &str) -> ExitCode {
    println!("BYE");
    let code = code.parse::<u8>().unwrap_or(1);
    ExitCode::from(code)
}

/// Prints `bytes` of text in lines, then END, and waits so the terminal stays open.
fn print_long(bytes: &str) -> ExitCode {
    let total: usize = bytes.parse().unwrap_or(0);
    let line = "x".repeat(900);
    let mut written = 0;
    while written < total {
        println!("{line}");
        written += line.len() + 2;
    }
    println!("END");
    io::stdout().flush().ok();
    thread::sleep(Duration::from_secs(30));
    ExitCode::SUCCESS
}

fn sleep_a_minute() -> ExitCode {
    println!("READY");
    io::stdout().flush().ok();
    thread::sleep(Duration::from_secs(60));
    ExitCode::SUCCESS
}

/// Starts a child that sleeps in the same job, and writes its process id to `pid_file`.
fn spawn_child(pid_file: &str) -> ExitCode {
    let Ok(exe) = env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let Ok(child) = Command::new(exe).arg("sleep").spawn() else {
        return ExitCode::FAILURE;
    };
    if std::fs::write(pid_file, child.id().to_string()).is_err() {
        return ExitCode::FAILURE;
    }
    sleep_a_minute()
}

#[cfg(windows)]
fn console_size() -> Option<(i16, i16)> {
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY: the info structure is valid when zeroed, and the call fills it in.
    unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if GetConsoleScreenBufferInfo(handle, &mut info) == 0 {
            return None;
        }
        let window = info.srWindow;
        Some((window.Right - window.Left + 1, window.Bottom - window.Top + 1))
    }
}

#[cfg(not(windows))]
fn console_size() -> Option<(i16, i16)> {
    None
}
