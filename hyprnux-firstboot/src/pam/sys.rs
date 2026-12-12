//! The binding to libpam, written by hand. It is the only module of the engine
//! that contains `unsafe` code; the crate denies it everywhere else.
//!
//! The binding does two jobs and nothing more: it runs a short list of PAM
//! steps for one service and one user, and it answers the questions PAM asks
//! through a conversation function. The conversation answers ONE kind of
//! question, a prompt whose answer is not shown (a password), with the secret
//! the caller hands in; a prompt whose answer is shown, a radio or a binary
//! prompt, and any count outside the bounds below, end the conversation with
//! an error. Messages and information texts are never read: they can hold a
//! user name.
//!
//! Memory: PAM frees the answers it receives with `free`, so they are made
//! with `malloc` and `calloc`, never with Rust's allocator. An answer the
//! module frees itself (when the conversation ends in an error halfway) is
//! wiped first. The copy of the password that PAM keeps in its handle is
//! wiped by PAM when the handle ends.
//!
//! Nothing here logs, formats or returns a text of PAM. A step that fails
//! returns the PAM status code, a number.

use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::marker::{PhantomData, PhantomPinned};
use std::ptr;
use std::slice;

use zeroize::Zeroize;

/// The status PAM gives a step that worked.
pub(super) const PAM_SUCCESS: c_int = 0;
/// The status of a failed allocation.
pub(super) const PAM_BUF_ERR: c_int = 5;
/// The status of a quality check that gave up after its retries.
pub(super) const PAM_MAXTRIES: c_int = 11;
/// The status of a conversation that cannot answer.
pub(super) const PAM_CONV_ERR: c_int = 19;
/// The status of a password the quality check refused.
pub(super) const PAM_AUTHTOK_ERR: c_int = 20;
/// The flag that keeps PAM from writing messages for the user.
const PAM_SILENT: c_int = 0x8000;

/// A prompt whose answer is not shown: a password.
const PAM_PROMPT_ECHO_OFF: c_int = 1;
/// A message that reports an error.
const PAM_ERROR_MSG: c_int = 3;
/// A message that only informs.
const PAM_TEXT_INFO: c_int = 4;

/// The most messages PAM sends in one call of the conversation (the constant
/// `PAM_MAX_NUM_MSG` of the headers); a call that says more is refused.
const MAX_MESSAGES: usize = 32;
/// The most prompts the conversation answers in one run of steps, for every
/// call of the conversation together. Setting a password asks twice (the
/// password and its confirmation) and the quality module asks again after a
/// refusal, up to three times.
const MAX_PROMPTS: usize = 8;

/// The handle of a PAM transaction, opaque to this module.
#[repr(C)]
struct PamHandle {
    _data: [u8; 0],
    _marker: PhantomData<(*mut u8, PhantomPinned)>,
}

/// One message of PAM to the user (`struct pam_message`).
#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

/// One answer to a message (`struct pam_response`).
#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

/// The conversation function PAM calls (`struct pam_conv`'s `conv`).
type Conversation = unsafe extern "C" fn(
    c_int,
    *const *const PamMessage,
    *mut *mut PamResponse,
    *mut c_void,
) -> c_int;

/// The conversation PAM is started with (`struct pam_conv`).
#[repr(C)]
struct PamConv {
    conv: Conversation,
    appdata_ptr: *mut c_void,
}

#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service_name: *const c_char,
        user: *const c_char,
        pam_conversation: *const PamConv,
        pamh: *mut *mut PamHandle,
    ) -> c_int;
    fn pam_end(pamh: *mut PamHandle, pam_status: c_int) -> c_int;
    fn pam_authenticate(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pamh: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_chauthtok(pamh: *mut PamHandle, flags: c_int) -> c_int;
}

// The C library's allocator: libpam frees what the conversation returns.
extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

/// One step of a PAM run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// `pam_chauthtok`: sets the password.
    ChangeToken,
    /// `pam_authenticate`: checks the password.
    Authenticate,
    /// `pam_acct_mgmt`: checks that the account may log in.
    AccountManagement,
}

/// What the conversation answers with and how many prompts it has answered.
struct Credentials<'a> {
    /// The password, with no NUL byte in it.
    password: &'a [u8],
    /// The prompts answered so far in this run.
    answered: Cell<usize>,
}

/// Runs `steps` in order for `user` under `service`, answering the prompts
/// with `password`, and stops at the first step that fails. The caller has
/// checked that neither text holds a NUL byte (a `CStr` cannot).
///
/// Returns the status code of the first step that did not work. A transaction
/// that was started is always ended.
pub(super) fn run(
    service: &CStr,
    user: &CStr,
    password: &[u8],
    steps: &[Step],
) -> Result<(), c_int> {
    let secret = Credentials {
        password,
        answered: Cell::new(0),
    };
    let conversation = PamConv {
        conv: converse,
        appdata_ptr: ptr::from_ref(&secret).cast_mut().cast::<c_void>(),
    };
    let mut handle: *mut PamHandle = ptr::null_mut();
    // SAFETY: `service` and `user` are NUL-terminated and outlive the call,
    // `conversation` and `secret` outlive the transaction (they are dropped
    // after `pam_end`), and `handle` is a valid place for the pointer PAM
    // writes.
    let started = unsafe { pam_start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle) };
    if started != PAM_SUCCESS || handle.is_null() {
        // A transaction that did not start has no handle to end.
        return Err(if started == PAM_SUCCESS {
            PAM_BUF_ERR
        } else {
            started
        });
    }
    let mut status = PAM_SUCCESS;
    for step in steps {
        // SAFETY: `handle` was returned by `pam_start` and is ended only
        // below, after the last step.
        status = unsafe {
            match step {
                Step::ChangeToken => pam_chauthtok(handle, PAM_SILENT),
                Step::Authenticate => pam_authenticate(handle, PAM_SILENT),
                Step::AccountManagement => pam_acct_mgmt(handle, PAM_SILENT),
            }
        };
        if status != PAM_SUCCESS {
            break;
        }
    }
    // SAFETY: `handle` is valid and is not used after this call. The status
    // tells the modules whether the run worked, as the PAM documents ask.
    // The result of `pam_end` carries no information the run needs.
    let _ended = unsafe { pam_end(handle, status) };
    if status == PAM_SUCCESS {
        Ok(())
    } else {
        Err(status)
    }
}

/// The conversation function PAM calls. It answers every prompt whose answer
/// is not shown with the password, ignores messages, and refuses anything
/// else.
///
/// # Safety
///
/// PAM calls it with `messages` pointing at `count` pointers to messages,
/// `responses` pointing at a place for the array of answers, and `appdata`
/// the pointer given to `pam_start`, which is a live [`Credentials`] for the whole
/// transaction. A pointer that is null is refused.
unsafe extern "C" fn converse(
    count: c_int,
    messages: *const *const PamMessage,
    responses: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    if messages.is_null() || responses.is_null() || appdata.is_null() {
        return PAM_CONV_ERR;
    }
    let Ok(count) = usize::try_from(count) else {
        return PAM_CONV_ERR;
    };
    if count == 0 || count > MAX_MESSAGES {
        return PAM_CONV_ERR;
    }
    // SAFETY: `appdata` is the `Credentials` this module gave to `pam_start`, alive
    // until `pam_end` and only read through a shared reference (the counter is
    // a `Cell`).
    let secret = unsafe { &*appdata.cast::<Credentials<'_>>() };
    // SAFETY: `calloc` returns zeroed memory or null: every answer starts as
    // "no text" with a zero return code.
    let answers = unsafe { calloc(count, size_of::<PamResponse>()) }.cast::<PamResponse>();
    if answers.is_null() {
        return PAM_BUF_ERR;
    }
    for index in 0..count {
        // SAFETY: PAM gives `count` message pointers.
        let message = unsafe { *messages.add(index) };
        if message.is_null() {
            // SAFETY: `answers` holds `count` answers made above.
            unsafe { discard(answers, count) };
            return PAM_CONV_ERR;
        }
        // SAFETY: a non-null message pointer from PAM points at a message.
        let style = unsafe { (*message).msg_style };
        match style {
            PAM_PROMPT_ECHO_OFF => {
                if secret.answered.get() >= MAX_PROMPTS {
                    // SAFETY: as above.
                    unsafe { discard(answers, count) };
                    return PAM_CONV_ERR;
                }
                secret.answered.set(secret.answered.get() + 1);
                let Some(copy) = copy_of(secret.password) else {
                    // SAFETY: as above.
                    unsafe { discard(answers, count) };
                    return PAM_BUF_ERR;
                };
                // SAFETY: `index < count`, inside the array made above.
                unsafe { (*answers.add(index)).resp = copy };
            }
            // Nothing to answer, and the text is never read.
            PAM_ERROR_MSG | PAM_TEXT_INFO => {}
            // A prompt whose answer is shown, a radio prompt, a binary
            // prompt: never answered with the password.
            _ => {
                // SAFETY: as above.
                unsafe { discard(answers, count) };
                return PAM_CONV_ERR;
            }
        }
    }
    // SAFETY: `responses` is non-null and is the place PAM reads the array
    // from; PAM frees the array and its texts.
    unsafe { *responses = answers };
    PAM_SUCCESS
}

/// A NUL-terminated copy of `password` made with `malloc`, or `None` when the
/// password holds a NUL byte or memory is short.
fn copy_of(password: &[u8]) -> Option<*mut c_char> {
    if password.contains(&0) {
        return None;
    }
    let size = password.len().checked_add(1)?;
    // SAFETY: `malloc` returns `size` bytes or null.
    let copy = unsafe { malloc(size) }.cast::<u8>();
    if copy.is_null() {
        return None;
    }
    // SAFETY: `copy` has room for `password.len() + 1` bytes and does not
    // overlap `password`.
    unsafe {
        ptr::copy_nonoverlapping(password.as_ptr(), copy, password.len());
        *copy.add(password.len()) = 0;
    }
    Some(copy.cast::<c_char>())
}

/// Wipes and frees the `count` answers at `answers` and the array itself.
///
/// # Safety
///
/// `answers` points at `count` answers, each with a null `resp` or a text made
/// by [`copy_of`], and nothing uses them afterwards.
unsafe fn discard(answers: *mut PamResponse, count: usize) {
    for index in 0..count {
        // SAFETY: `index < count`.
        let text = unsafe { (*answers.add(index)).resp };
        if !text.is_null() {
            // SAFETY: a text of `copy_of` is NUL-terminated and `malloc`ed.
            let length = unsafe { CStr::from_ptr(text) }.to_bytes().len();
            // SAFETY: `text` points at `length + 1` writable bytes.
            unsafe { slice::from_raw_parts_mut(text.cast::<u8>(), length + 1) }.zeroize();
            // SAFETY: made by `malloc`, freed once.
            unsafe { free(text.cast::<c_void>()) };
        }
    }
    // SAFETY: made by `calloc`, freed once.
    unsafe { free(answers.cast::<c_void>()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message of `style` with no text: the conversation never reads it.
    fn message(style: c_int) -> PamMessage {
        PamMessage {
            msg_style: style,
            msg: ptr::null(),
        }
    }

    /// Calls the conversation with `styles` as the messages and a secret that
    /// has already answered `answered` prompts. Returns the status and the
    /// answers' texts (`None` for an answer with no text), and frees what the
    /// conversation made, as PAM does.
    fn ask(
        styles: &[c_int],
        password: &[u8],
        answered: usize,
    ) -> (c_int, Option<Vec<Option<Vec<u8>>>>, usize) {
        let secret = Credentials {
            password,
            answered: Cell::new(answered),
        };
        let messages: Vec<PamMessage> = styles.iter().map(|style| message(*style)).collect();
        let pointers: Vec<*const PamMessage> = messages.iter().map(ptr::from_ref).collect();
        let mut answers: *mut PamResponse = ptr::null_mut();
        let count = c_int::try_from(styles.len()).unwrap();
        // SAFETY: the pointers are the ones the function documents.
        let status = unsafe {
            converse(
                count,
                pointers.as_ptr(),
                &mut answers,
                ptr::from_ref(&secret).cast_mut().cast::<c_void>(),
            )
        };
        let texts = if answers.is_null() {
            None
        } else {
            let mut texts = Vec::new();
            for index in 0..styles.len() {
                // SAFETY: the conversation made `styles.len()` answers.
                let text = unsafe { (*answers.add(index)).resp };
                if text.is_null() {
                    texts.push(None);
                } else {
                    // SAFETY: a text of the conversation is NUL-terminated.
                    texts.push(Some(unsafe { CStr::from_ptr(text) }.to_bytes().to_vec()));
                }
            }
            // SAFETY: the answers are ours now, as they are PAM's in a run.
            unsafe { discard(answers, styles.len()) };
            Some(texts)
        };
        (status, texts, secret.answered.get())
    }

    #[test]
    fn a_hidden_prompt_is_answered_with_the_password_and_counted() {
        let (status, texts, answered) = ask(&[PAM_PROMPT_ECHO_OFF], b"correct horse", 0);
        assert_eq!(status, PAM_SUCCESS);
        assert_eq!(texts, Some(vec![Some(b"correct horse".to_vec())]));
        assert_eq!(answered, 1);
    }

    #[test]
    fn two_hidden_prompts_in_one_call_get_the_same_password() {
        let (status, texts, answered) = ask(
            &[PAM_PROMPT_ECHO_OFF, PAM_PROMPT_ECHO_OFF],
            b"correct horse",
            0,
        );
        assert_eq!(status, PAM_SUCCESS);
        assert_eq!(
            texts,
            Some(vec![
                Some(b"correct horse".to_vec()),
                Some(b"correct horse".to_vec())
            ])
        );
        assert_eq!(answered, 2);
    }

    #[test]
    fn messages_are_given_no_answer() {
        let (status, texts, answered) = ask(
            &[PAM_ERROR_MSG, PAM_PROMPT_ECHO_OFF, PAM_TEXT_INFO],
            b"correct horse",
            0,
        );
        assert_eq!(status, PAM_SUCCESS);
        assert_eq!(
            texts,
            Some(vec![None, Some(b"correct horse".to_vec()), None])
        );
        assert_eq!(answered, 1);
    }

    #[test]
    fn a_prompt_whose_answer_is_shown_is_refused_and_nothing_is_returned() {
        let (status, texts, _) = ask(&[PAM_PROMPT_ECHO_OFF, 2], b"correct horse", 0);
        assert_eq!(status, PAM_CONV_ERR);
        assert_eq!(texts, None);
    }

    #[test]
    fn a_radio_prompt_and_a_binary_prompt_are_refused() {
        for style in [5, 7, 0, -1, 99] {
            let (status, texts, _) = ask(&[style], b"correct horse", 0);
            assert_eq!(status, PAM_CONV_ERR, "{style}");
            assert_eq!(texts, None, "{style}");
        }
    }

    #[test]
    fn no_more_than_the_bounded_number_of_prompts_is_answered_in_a_run() {
        let (status, texts, answered) = ask(&[PAM_PROMPT_ECHO_OFF], b"x", MAX_PROMPTS - 1);
        assert_eq!(status, PAM_SUCCESS);
        assert_eq!(texts, Some(vec![Some(b"x".to_vec())]));
        assert_eq!(answered, MAX_PROMPTS);
        let (status, texts, _) = ask(&[PAM_PROMPT_ECHO_OFF], b"x", MAX_PROMPTS);
        assert_eq!(status, PAM_CONV_ERR);
        assert_eq!(texts, None);
        let (status, texts, _) = ask(
            &[PAM_PROMPT_ECHO_OFF, PAM_PROMPT_ECHO_OFF],
            b"x",
            MAX_PROMPTS - 1,
        );
        assert_eq!(status, PAM_CONV_ERR);
        assert_eq!(texts, None);
    }

    #[test]
    fn a_call_with_no_message_or_too_many_is_refused() {
        let (status, texts, _) = ask(&[], b"x", 0);
        assert_eq!(status, PAM_CONV_ERR);
        assert_eq!(texts, None);
        let styles = [PAM_TEXT_INFO; MAX_MESSAGES + 1];
        let (status, texts, _) = ask(&styles, b"x", 0);
        assert_eq!(status, PAM_CONV_ERR);
        assert_eq!(texts, None);
        let styles = [PAM_TEXT_INFO; MAX_MESSAGES];
        let (status, _, _) = ask(&styles, b"x", 0);
        assert_eq!(status, PAM_SUCCESS);
    }

    #[test]
    fn a_password_with_a_nul_byte_is_never_copied() {
        let (status, texts, _) = ask(&[PAM_PROMPT_ECHO_OFF], b"ab\0cd", 0);
        assert_eq!(status, PAM_BUF_ERR);
        assert_eq!(texts, None);
    }

    #[test]
    fn a_null_pointer_from_pam_is_refused() {
        let secret = Credentials {
            password: b"x",
            answered: Cell::new(0),
        };
        let appdata = ptr::from_ref(&secret).cast_mut().cast::<c_void>();
        let message = message(PAM_PROMPT_ECHO_OFF);
        let pointers = [ptr::from_ref(&message)];
        let mut answers: *mut PamResponse = ptr::null_mut();
        // SAFETY: each call passes one null pointer, which the function
        // refuses before it reads anything.
        unsafe {
            assert_eq!(
                converse(1, ptr::null(), &mut answers, appdata),
                PAM_CONV_ERR
            );
            assert_eq!(
                converse(1, pointers.as_ptr(), ptr::null_mut(), appdata),
                PAM_CONV_ERR
            );
            assert_eq!(
                converse(1, pointers.as_ptr(), &mut answers, ptr::null_mut()),
                PAM_CONV_ERR
            );
        }
        let null_message: [*const PamMessage; 1] = [ptr::null()];
        // SAFETY: the one message pointer is null, which is refused.
        let status = unsafe { converse(1, null_message.as_ptr(), &mut answers, appdata) };
        assert_eq!(status, PAM_CONV_ERR);
        assert!(answers.is_null());
    }
}
