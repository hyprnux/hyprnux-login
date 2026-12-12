//! Root engine of the first-boot assistant: validated values, the one-way state
//! machine, the arming gate, the facts it decides from, the request grammar,
//! the crash-consistent state file, the settings it applies, the account it
//! creates and gives a password, the disk passphrase it replaces, the closing of the first boot, the
//! resume offset of the hibernation file it keeps in the boot entries and the socket
//! server that answers the greeter. The binary only parses its command line
//! and calls into this library.

pub mod account;
pub mod accounts;
pub mod apply;
pub mod arm;
pub mod catalog;
pub mod collect;
pub mod console;
pub mod console_keymap;
pub mod disk;
pub mod done;
pub mod error;
pub mod finish;
pub mod gate;
pub mod initramfs;
pub mod pam;
pub mod prefill;
pub mod process;
#[cfg(test)]
mod protocol_doc;
pub mod resume_offset;
pub mod rootfs;
pub mod server;
pub mod state;
pub mod store;
pub mod sync_initramfs;
pub mod validate;
pub mod wire;
pub mod zoneinfo;
