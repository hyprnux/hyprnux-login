//! Command line entry of the first-boot engine.

use std::error::Error;
use std::io::Write;
use std::process::ExitCode;

use hyprnux_firstboot::arm::arm;
use hyprnux_firstboot::collect::{ignore_note, Env, Paths};
use hyprnux_firstboot::console::{self, Outcome, SystemTerminal};
use hyprnux_firstboot::pam::{SystemPam, NO_PAM};
use hyprnux_firstboot::process::SystemRunner;
use hyprnux_firstboot::resume_offset::run_command;
use hyprnux_firstboot::server::{greeter_uid, inherited_listener, serve, Limits};
use hyprnux_firstboot::store::Store;
use hyprnux_firstboot::sync_initramfs::sync_initramfs;

/// Exit code of a command that ran to an answer, a closed gate included.
const EXIT_OK: u8 = 0;
/// Exit code of a command that could not reach an answer; the gate is closed.
const EXIT_FAILED: u8 = 1;
/// Exit code for a command that does not exist.
const EXIT_USAGE: u8 = 2;
/// The uid the engine's directories and files must belong to.
const ROOT_UID: u32 = 0;
/// The command that runs the arming step.
const ARM_COMMAND: &str = "arm";
/// The command that serves the greeter on the socket systemd passes in.
const SERVE_COMMAND: &str = "serve";
/// The command that asks the questions of the wizard on the console, for the
/// machine where the greeter cannot run.
const CONSOLE_COMMAND: &str = "console";
/// The command that brings the initramfs images in step with the console file
/// once the first boot is over, for the path unit and the pacman hook.
const SYNC_INITRAMFS_COMMAND: &str = "sync-initramfs";
/// The command that brings the resume offset of the hibernation file in the
/// boot entries, and in the kernel, in step with the file, for the unit that
/// runs at each boot.
const SYNC_RESUME_OFFSET_COMMAND: &str = "sync-resume-offset";

fn main() -> ExitCode {
    // A process that holds a password must leave no core dump behind. A failure
    // is ignored: nothing more can be done.
    let _ = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    match (command, args.next()) {
        (Some(command), None) if command == ARM_COMMAND => run_arm(),
        (Some(command), None) if command == SERVE_COMMAND => run_serve(),
        (Some(command), None) if command == CONSOLE_COMMAND => run_console(),
        (Some(command), None) if command == SYNC_INITRAMFS_COMMAND => run_sync_initramfs(),
        (Some(command), None) if command == SYNC_RESUME_OFFSET_COMMAND => run_sync_resume_offset(),
        _ => {
            say(&format!(
                "usage: hyprnux-firstboot {ARM_COMMAND} | {SERVE_COMMAND} | {CONSOLE_COMMAND} | {SYNC_INITRAMFS_COMMAND} | {SYNC_RESUME_OFFSET_COMMAND}"
            ));
            ExitCode::from(EXIT_USAGE)
        }
    }
}

/// Runs the arming step against the real system and reports to the journal
/// through the standard error.
fn run_arm() -> ExitCode {
    let env = Env {
        paths: Paths::system(),
        runner: &SystemRunner,
        // The arming step never checks or sets a password: it is given no PAM,
        // and only the serving path holds the real one.
        pam: &NO_PAM,
        note: &ignore_note,
    };
    let report = arm(&env, ROOT_UID);
    for line in report.journal_lines() {
        say(&line);
    }
    if report.outcome.is_ok() {
        ExitCode::from(EXIT_OK)
    } else {
        ExitCode::from(EXIT_FAILED)
    }
}

/// Serves the greeter against the real system until the server ends, and
/// reports to the journal through the standard error.
fn run_serve() -> ExitCode {
    let pam = SystemPam::new();
    let env = Env {
        paths: Paths::system(),
        runner: &SystemRunner,
        pam: &pam,
        // A disk step says that it begins as it begins, not with the notes of
        // the call that come back when it is over: a line is on the journal
        // before its step's effect.
        note: &say,
    };
    match serve_system(&env) {
        Ok(()) => ExitCode::from(EXIT_OK),
        Err(error) => {
            say(&format!("serve: {error}"));
            ExitCode::from(EXIT_FAILED)
        }
    }
}

/// What `serve` does, in the order its steps can fail: the state, the account
/// to serve, the socket, then the server itself.
fn serve_system(env: &Env<'_>) -> Result<(), Box<dyn Error>> {
    let store = Store::open(&env.paths.state_dir, ROOT_UID)?;
    let uid = greeter_uid(env)?;
    let listener = inherited_listener(env)?;
    serve(env, &store, listener, uid, Limits::SYSTEM, &mut say)?;
    Ok(())
}

/// Asks the questions of the wizard on the console against the real system
/// and reports to the journal through the standard error. A machine that is
/// already set up is an answer, not a failure.
fn run_console() -> ExitCode {
    let pam = SystemPam::new();
    let env = Env {
        paths: Paths::system(),
        runner: &SystemRunner,
        pam: &pam,
        note: &say,
    };
    match console_system(&env) {
        Ok(Outcome::Finished | Outcome::AlreadyConfigured) => ExitCode::from(EXIT_OK),
        Err(error) => {
            say(&format!("console: {error}"));
            ExitCode::from(EXIT_FAILED)
        }
    }
}

/// What `console` does, in the order its steps can fail: the state, then the
/// dialogue itself.
fn console_system(env: &Env<'_>) -> Result<Outcome, Box<dyn Error>> {
    let store = Store::open(&env.paths.state_dir, ROOT_UID)?;
    let outcome = console::run(env, &store, &mut SystemTerminal::new(), &mut say)?;
    Ok(outcome)
}

/// Brings the initramfs images in step with the console file against the real
/// system, and reports to the standard error: the journal when a unit runs it,
/// the output of pacman when the hook does. A machine whose first boot is not
/// over is an answer, not a failure: nothing is said and nothing is done. The
/// only lines are the one for a rebuild and `failed:` with the error, which
/// never carries a keymap, a path or the output of a program.
fn run_sync_initramfs() -> ExitCode {
    // Only root may touch the images, and the standard error is the place to
    // say so: no directory is looked at before this.
    if !rustix::process::geteuid().is_root() {
        say("failed: the initramfs update must run as root");
        return ExitCode::from(EXIT_FAILED);
    }
    let env = Env {
        paths: Paths::system(),
        runner: &SystemRunner,
        pam: &NO_PAM,
        // The notes of the disk steps name keymaps and files: this command
        // keeps to its own lines.
        note: &ignore_note,
    };
    match sync_initramfs(&env, ROOT_UID) {
        Ok(outcome) => {
            if let Some(line) = outcome.journal_line() {
                say(line);
            }
            ExitCode::from(EXIT_OK)
        }
        Err(error) => {
            say(&format!("failed: {error}"));
            ExitCode::from(EXIT_FAILED)
        }
    }
}

/// Brings the boot entries in step with the resume offset of the hibernation
/// file against the real system, and reports to the standard error, which is
/// the journal when the unit runs it. A machine that was not
/// started to resume, or whose hibernation file is not in use, is an answer,
/// not a failure: nothing is done. The lines are those of
/// `resume_offset::run_command`: the entries left as they are, the one before
/// the renames and the one after them, the outcome and `failed:` with the
/// error, none of which carries a line of a configuration file or the output
/// of a program.
fn run_sync_resume_offset() -> ExitCode {
    let env = Env {
        paths: Paths::system(),
        runner: &SystemRunner,
        pam: &NO_PAM,
        note: &ignore_note,
    };
    ExitCode::from(run_command(
        &env,
        rustix::process::geteuid().is_root(),
        &say,
    ))
}

/// Writes one line to the standard error.
fn say(line: &str) {
    // A closed standard error leaves nowhere to report to, and the exit code
    // already says whether the command reached an answer.
    let _ = writeln!(std::io::stderr(), "{line}");
}
