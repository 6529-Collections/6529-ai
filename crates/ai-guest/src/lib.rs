//! `ai6529-init`, the program a VM session's image boots, in Firecracker
//! on Linux and in Apple's Virtualization framework on a Mac: its init, and
//! the guest agent that runs the host's commands.
//!
//! The kernel starts it as PID 1 (`linux::init`). It mounts the guest's
//! file systems, with the image's root under an overlay held in memory, and
//! the session's workspace at `/workspace`. It makes a cgroup that holds
//! the session's processes to the process limit, then starts itself a
//! second time as the agent (`linux::agent`) and reaps orphans for as
//! long as the VM runs.
//!
//! The agent listens on vsock and serves one command per connection
//! ([`serve`]), in the frames `ai_host::agent` describes. Each command
//! starts through a third role, `ai6529-init exec`, which joins the
//! session's cgroup, sets no-new-privileges and drops to the session's
//! user before it runs the command. The agent also writes checkpoints of
//! the workspace, unpacks a checkpoint into it, and powers the VM off when
//! the host asks.
//!
//! A VM of Apple's Virtualization framework has no network device. There
//! the init formats a blank workspace, gives the loopback device the
//! proxy's address ([`netlink`]), and the agent carries each connection
//! to that address over vsock to the host ([`forward`]).
//!
//! Everything here but [`boot`], [`forward`], [`frames`], [`netlink`] and
//! [`serve`] is Linux only.

pub mod boot;
pub mod forward;
pub mod frames;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod netlink;
pub mod refresh;
pub mod serve;
