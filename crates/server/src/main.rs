//! The `yukioshi-server` program: the front, started from the command line.
#![forbid(unsafe_code)]

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use tokio::io::AsyncReadExt;
use yukioshi_server::cli::{self, Options};
use yukioshi_server::config::{ServerConfig, Upstream};
use yukioshi_server::service_file::{self, Registration};
use yukioshi_server::{ServerError, start};

fn main() -> ExitCode {
    let options = match cli::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("yukioshi-server: could not start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("yukioshi-server: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    let config = config_from(&options)?;
    let registration =
        options.service.as_deref().map(|path| registration_for(path, &config)).transpose()?;
    let running = start(config).await?;
    if let Some((path, record)) = registration.as_ref() {
        let mut record = record.clone();
        record.url = running.url();
        if let Err(source) = service_file::write(path, &record) {
            running.shutdown().await;
            return Err(Box::new(ServerError::ServiceFile(source)));
        }
    }
    if options.stdio {
        // Written without `println!`, which panics when stdout is closed; a closed stdout is an error to report.
        let mut stdout = std::io::stdout();
        writeln!(stdout, "{}", serde_json::json!({ "url": running.url() }))?;
        stdout.flush()?;
        wait_for_stdin_close().await;
    } else {
        wait_for_interrupt().await;
    }
    let url = running.url();
    running.shutdown().await;
    if let Some((path, record)) = registration.as_ref() {
        let mut record = record.clone();
        record.url = url;
        let _ = service_file::remove_if_owned(path, &record);
    }
    Ok(())
}

fn config_from(options: &Options) -> Result<ServerConfig, Box<dyn std::error::Error>> {
    let password = cli::password_from_env(|name| std::env::var(name).ok())
        .ok_or(ServerError::MissingPassword)?;
    let upstream = Upstream::parse(options.upstream.as_deref().unwrap_or(""))?;
    let mut config = ServerConfig::new(password, upstream)?;
    config.username = cli::username_from_env(|name| std::env::var(name).ok());
    config.port = options.port;
    config.cors = options.cors.clone();
    config.machines = options.machines;
    if let Some(version) = &options.version {
        config.version = version.clone();
    }
    Ok(config)
}

/// The record to write for the service file. The URL is filled in once the listener is bound.
fn registration_for(
    path: &Path,
    config: &ServerConfig,
) -> Result<(std::path::PathBuf, Registration), Box<dyn std::error::Error>> {
    let record = Registration {
        id: service_file::random_id()?,
        version: config.version.clone(),
        url: String::new(),
        pid: std::process::id(),
        password: config.password.expose().to_owned(),
    };
    Ok((path.to_path_buf(), record))
}

/// Returns when the standard input reaches its end, which is how a parent process ends the server.
async fn wait_for_stdin_close() {
    let mut stdin = tokio::io::stdin();
    let mut buffer = [0u8; 512];
    loop {
        match stdin.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// Returns on Ctrl+C, and on SIGTERM where the system has it, so a stopped service removes its registration.
async fn wait_for_interrupt() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
