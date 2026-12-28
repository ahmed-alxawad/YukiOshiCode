// Parts of this file are adapted from herdr-core, crates/herdr-core/src/platform/windows.rs, at
// commit b7a5ad18f4c96ed49d1242d7aa43dc07abfde70e, licensed under the Apache License 2.0. The
// SDDL building and the owner SID lookup were taken over. Changed: the pipe grants only this
// account (no SYSTEM entry, no integrity label), and each caller's account is checked on connect.
//
//! Windows named pipes. The pipe's permission list names this account only, so a sandboxed command
//! running under a restricted token of the same user cannot open it, and remote clients are refused.
//! A caller whose account cannot be read, or differs, is dropped without a reply.

use crate::pipe_name;
use std::{io, path::Path, sync::Arc};

use std::time::Duration;

/// How many times the next pipe instance is tried, and how long to wait between tries.
const INSTANCE_TRIES: u32 = 10;
const INSTANCE_RETRY_WAIT: Duration = Duration::from_millis(50);

use tokio::{
    io::{ReadHalf, WriteHalf},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::sleep,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

use crate::{
    TransportError,
    connection::{self, Context, resume_panics, stopped},
    peer,
    windows_security::{
        AccountSecurity, client_pid, current_user_sid, package_sid, process_is_job_client,
        process_may_talk,
    },
};

/// Who may use a pipe: this account, and for a job's pipe the job's own AppContainer.
struct Callers {
    own_sid: String,
    /// The containers of the job whose pipe this is; empty for every other pipe.
    packages: Vec<String>,
}

impl Callers {
    /// The caller's process id, if the caller may use the pipe. `None` when the caller cannot be read,
    /// belongs to another account, or is sandboxed and not in this pipe's container: it is refused.
    fn pid_of(&self, pipe: &NamedPipeServer) -> Option<u32> {
        let pid = client_pid(pipe).ok()?;
        let may = match self.packages.is_empty() {
            false => process_is_job_client(pid, &self.own_sid, &self.packages),
            true => process_may_talk(pid, &self.own_sid),
        };
        may.ok()?.then_some(pid)
    }
}

fn create_instance(
    name: &str,
    security: &AccountSecurity,
    first: bool,
) -> io::Result<NamedPipeServer> {
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first).reject_remote_clients(true);
    let mut attributes = security.attributes();
    // SAFETY: `attributes` and the descriptor it points to live for the call, and the system copies
    // the descriptor when the pipe is created.
    unsafe {
        options.create_with_security_attributes_raw(
            name,
            (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
        )
    }
}

pub(crate) async fn serve(
    path: &Path,
    container: Option<String>,
    ctx: Arc<Context>,
    stop: watch::Receiver<bool>,
) -> Result<JoinHandle<Result<(), TransportError>>, TransportError> {
    let name = pipe_name(path)?;
    let own_sid = current_user_sid()?;
    let packages = container
        .as_deref()
        .map(yukioshi_agent_protocol::job_container_slots)
        .unwrap_or_default()
        .iter()
        .map(|name| package_sid(name))
        .collect::<io::Result<Vec<_>>>()?;
    let security = match packages.is_empty() {
        false => AccountSecurity::for_job(&own_sid, &packages)?,
        true => AccountSecurity::for_account(&own_sid)?,
    };
    // With first_pipe_instance, a name that is already in use fails with access denied.
    let first = create_instance(&name, &security, true).map_err(|error| {
        if error.kind() == io::ErrorKind::PermissionDenied {
            TransportError::AlreadyRunning(path.to_path_buf())
        } else {
            TransportError::Io(error)
        }
    })?;
    let callers = Callers { own_sid, packages };
    Ok(tokio::spawn(accept_loop(name, security, callers, first, ctx, stop)))
}

async fn accept_loop(
    name: String,
    security: AccountSecurity,
    callers: Callers,
    mut server: NamedPipeServer,
    ctx: Arc<Context>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), TransportError> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => break,
            Some(joined) = connections.join_next(), if !connections.is_empty() => resume_panics(joined),
            connected = server.connect() => {
                let mut tries = 1;
                // The next instance exists before this one is handed over, so a client never finds
                // no pipe to open.
                let next = loop {
                    match create_instance(&name, &security, false) {
                        Ok(next) => break next,
                        // A failure can be temporary, such as a shortage of handles: it is tried again
                        // before it ends the server.
                        Err(error) if tries == INSTANCE_TRIES => return Err(error.into()),
                        Err(_) => {
                            tries += 1;
                            sleep(INSTANCE_RETRY_WAIT).await;
                        }
                    }
                };
                let current = std::mem::replace(&mut server, next);
                if connected.is_ok() {
                    admit(current, &callers, &ctx, &stop, &mut connections);
                }
            }
        }
    }
    while let Some(joined) = connections.join_next().await {
        resume_panics(joined);
    }
    Ok(())
}

fn admit(
    pipe: NamedPipeServer,
    callers: &Callers,
    ctx: &Arc<Context>,
    stop: &watch::Receiver<bool>,
    connections: &mut JoinSet<()>,
) {
    let Some(pid) = callers.pid_of(&pipe) else {
        return;
    };
    if connections.len() >= ctx.limits.connections {
        // Best effort: a new pipe has room for this one short line.
        let _ = pipe.try_write(&connection::too_many_clients_line(ctx.limits.connections));
        return;
    }
    let (reader, writer): (ReadHalf<NamedPipeServer>, WriteHalf<NamedPipeServer>) =
        tokio::io::split(pipe);
    connections.spawn(connection::run(
        reader,
        writer,
        peer::caller(Some(pid), ctx.members.as_deref()),
        ctx.clone(),
        stop.clone(),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pipe must name this account and nobody else: no SYSTEM, Everyone, Authenticated Users or
    /// the logon session. A sandboxed command has those SIDs in its restricted token.
    #[test]
    fn pipe_permissions_name_only_this_account() {
        let own = current_user_sid().expect("own SID reads");
        let security = AccountSecurity::for_account(&own).expect("descriptor builds");
        let entries = security.dacl_entries().expect("descriptor reads back");
        assert_eq!(entries.len(), 1, "exactly one access entry: {entries:?}");
        assert!(entries[0].allow && entries[0].sid == own, "entry names this account: {entries:?}");
    }

    /// A job's pipe names this account and the job's containers, never every package, and a
    /// container may not make instances of the pipe.
    #[test]
    fn job_pipe_permissions_name_the_account_and_one_container() {
        let own = current_user_sid().expect("own SID reads");
        let package = package_sid("yk.job-1-test").expect("package SID derives");
        assert_ne!(package, package_sid("yk.job-2-test").expect("package SID derives"));
        let security = AccountSecurity::for_job(&own, std::slice::from_ref(&package))
            .expect("descriptor builds");
        let entries = security.dacl_entries().expect("descriptor reads back");
        assert_eq!(entries.len(), 2, "two access entries: {entries:?}");
        assert!(
            entries.iter().any(|ace| ace.sid == package && ace.mask == 0x12019b),
            "{entries:?}"
        );
        // Never every package (ALL APPLICATION PACKAGES).
        assert!(entries.iter().all(|ace| ace.sid != "S-1-15-2-1"), "{entries:?}");
    }
}
