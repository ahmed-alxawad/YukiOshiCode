//! The seccomp filter of the Linux sandbox: an extra layer under bubblewrap. It is a classic BPF
//! program written here by hand (no dependency), read by bubblewrap with `--seccomp`.
//!
//! The filter allows every system call except a fixed list, which fails with EPERM (it never kills
//! the job). A socket of a family other than AF_UNIX, AF_INET, AF_INET6 and AF_NETLINK fails too.
//! A call made with another audit architecture, or with the x32 bit set, fails with EPERM.
//!
//! Mount and namespace calls are not in the list: the agents that could need an inner sandbox or a
//! browser (their user namespaces) are not known to be free of them, so none is blocked.
//!
//! The program is written from the kernel's documented `seccomp_data` layout and the BPF
//! instruction encoding. No text was taken from another project.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The audit architecture of the target (`AUDIT_ARCH_*`). Any other target has no filter: the job is
/// refused rather than run without one.
fn audit_arch() -> Result<u32, io::Error> {
    #[cfg(target_arch = "x86_64")]
    return Ok(0xC000_003E);
    #[cfg(target_arch = "aarch64")]
    return Ok(0xC000_00B7);
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    Err(invalid("no filter is written for this architecture"))
}

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JA: u16 = 0x05;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JGE_K: u16 = 0x35;
const BPF_RET_K: u16 = 0x06;

/// `seccomp_data` offsets: `nr`, `arch`, and the low half of `args[0]` (little-endian targets).
const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
const OFF_ARG0: u32 = 16;

const RET_ALLOW: u32 = 0x7fff_0000;
const RET_ERRNO: u32 = 0x0005_0000;
const EPERM: u32 = 1;

/// Calls with the x32 ABI bit set (on x86_64, `__X32_SYSCALL_BIT`).
const X32_BIT: u32 = 0x4000_0000;

/// The socket families a job may open. Anything else fails with EPERM.
const FAMILIES: [u32; 4] =
    [libc::AF_UNIX as u32, libc::AF_INET as u32, libc::AF_INET6 as u32, libc::AF_NETLINK as u32];

/// `libc` does not name this call for musl on aarch64. The number there is the one of the kernel's
/// generic table (include/uapi/asm-generic/unistd.h).
#[cfg(target_arch = "aarch64")]
const SYS_KEXEC_FILE_LOAD: libc::c_long = 294;
#[cfg(not(target_arch = "aarch64"))]
const SYS_KEXEC_FILE_LOAD: libc::c_long = libc::SYS_kexec_file_load;

/// The calls that fail with EPERM for every job.
const DENIED: &[libc::c_long] = &[
    // Kernel modules, kernel replacement, reboot, swap and process accounting.
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_kexec_load,
    SYS_KEXEC_FILE_LOAD,
    libc::SYS_reboot,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_acct,
    // The kernel's tracing, keys, fault handling and asynchronous I/O interfaces, which are the
    // common routes out of a sandbox. Each is only used by tools that a job does not need.
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_userfaultfd,
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_open_by_handle_at,
    libc::SYS_quotactl,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ins {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

/// Which field of an instruction a jump to a label is written in.
#[derive(Clone, Copy)]
enum Field {
    True,
    False,
    Always,
}

struct Fixup {
    at: usize,
    field: Field,
    label: usize,
}

/// A small assembler: jumps name labels, and the offsets are set when the program is complete.
#[derive(Default)]
struct Asm {
    ins: Vec<Ins>,
    labels: Vec<Option<usize>>,
    fixups: Vec<Fixup>,
}

impl Asm {
    fn label(&mut self) -> usize {
        self.labels.push(None);
        self.labels.len() - 1
    }

    fn place(&mut self, label: usize) {
        self.labels[label] = Some(self.ins.len());
    }

    fn stmt(&mut self, code: u16, k: u32) {
        self.ins.push(Ins { code, jt: 0, jf: 0, k });
    }

    /// A conditional jump on `A == k` or `A >= k`. `None` means the next instruction.
    fn jump(&mut self, code: u16, k: u32, on_true: Option<usize>, on_false: Option<usize>) {
        let at = self.ins.len();
        self.ins.push(Ins { code, jt: 0, jf: 0, k });
        if let Some(label) = on_true {
            self.fixups.push(Fixup { at, field: Field::True, label });
        }
        if let Some(label) = on_false {
            self.fixups.push(Fixup { at, field: Field::False, label });
        }
    }

    fn jump_always(&mut self, label: usize) {
        let at = self.ins.len();
        self.ins.push(Ins { code: BPF_JMP_JA, jt: 0, jf: 0, k: 0 });
        self.fixups.push(Fixup { at, field: Field::Always, label });
    }

    fn finish(mut self) -> Result<Vec<Ins>, io::Error> {
        for fixup in &self.fixups {
            let target = self.labels[fixup.label].ok_or_else(|| invalid("unplaced label"))?;
            let next = fixup.at + 1;
            if target < next {
                return Err(invalid("backward jump"));
            }
            let offset = target - next;
            let ins = &mut self.ins[fixup.at];
            match fixup.field {
                Field::Always => {
                    ins.k = u32::try_from(offset).map_err(|_| invalid("jump too far"))?
                }
                Field::True => {
                    ins.jt = u8::try_from(offset).map_err(|_| invalid("jump too far"))?;
                }
                Field::False => {
                    ins.jf = u8::try_from(offset).map_err(|_| invalid("jump too far"))?;
                }
            }
        }
        Ok(self.ins)
    }
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("seccomp filter: {why}"))
}

/// The filter program for this target. Wrong architecture and x32 calls fail with EPERM.
fn program() -> Result<Vec<Ins>, io::Error> {
    let arch = audit_arch()?;
    let mut asm = Asm::default();
    let deny = asm.label();
    let allow = asm.label();

    asm.stmt(BPF_LD_W_ABS, OFF_ARCH);
    asm.jump(BPF_JMP_JEQ_K, arch, None, Some(deny));
    asm.stmt(BPF_LD_W_ABS, OFF_NR);
    asm.jump(BPF_JMP_JGE_K, X32_BIT, Some(deny), None);
    for nr in DENIED {
        asm.jump(BPF_JMP_JEQ_K, *nr as u32, Some(deny), None);
    }

    // socket(domain, ...): the family must be one of FAMILIES.
    let after_socket = asm.label();
    asm.jump(BPF_JMP_JEQ_K, libc::SYS_socket as u32, None, Some(after_socket));
    asm.stmt(BPF_LD_W_ABS, OFF_ARG0);
    for family in FAMILIES {
        asm.jump(BPF_JMP_JEQ_K, family, Some(after_socket), None);
    }
    asm.jump_always(deny);

    // socketpair(domain, ...): the same families.
    asm.place(after_socket);
    asm.stmt(BPF_LD_W_ABS, OFF_NR);
    let after_pair = asm.label();
    asm.jump(BPF_JMP_JEQ_K, libc::SYS_socketpair as u32, None, Some(after_pair));
    asm.stmt(BPF_LD_W_ABS, OFF_ARG0);
    for family in FAMILIES {
        asm.jump(BPF_JMP_JEQ_K, family, Some(after_pair), None);
    }
    asm.jump_always(deny);

    asm.place(after_pair);
    asm.place(allow);
    asm.stmt(BPF_RET_K, RET_ALLOW);
    asm.place(deny);
    asm.stmt(BPF_RET_K, RET_ERRNO | EPERM);
    asm.finish()
}

/// The filter as bytes, in the layout of `struct sock_filter` on this target.
pub(crate) fn bytes() -> Result<Vec<u8>, io::Error> {
    let mut out = Vec::new();
    for ins in program()? {
        out.extend_from_slice(&ins.code.to_ne_bytes());
        out.push(ins.jt);
        out.push(ins.jf);
        out.extend_from_slice(&ins.k.to_ne_bytes());
    }
    Ok(out)
}

/// Writes the filter into `folder` (private to the user) and returns its path. The file is replaced
/// through a temporary file, so a job that starts while another writes it reads a whole filter.
pub(crate) fn write_filter(folder: &Path) -> io::Result<PathBuf> {
    crate::profile::create_private(folder)?;
    let bytes = bytes()?;
    let path = folder.join(format!("filter-{}-v1.bpf", std::env::consts::ARCH));
    if std::fs::read(&path).ok().as_deref() == Some(bytes.as_slice()) {
        return Ok(path);
    }
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let temp = folder.join(format!(
        ".filter-{}-{}.tmp",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&temp, &bytes)?;
    std::fs::rename(&temp, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_a_whole_number_of_instructions_and_fits_bpf() {
        let program = program().unwrap();
        assert!(program.len() > 10 && program.len() < 4096);
        assert_eq!(bytes().unwrap().len(), program.len() * 8);
    }

    #[test]
    fn the_listed_calls_are_numbered_for_this_target() {
        assert!(DENIED.contains(&libc::SYS_bpf));
        assert!(DENIED.contains(&libc::SYS_io_uring_setup));
        assert!(!DENIED.contains(&libc::SYS_ptrace));
    }
}
