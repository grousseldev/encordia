//! The pure rules of a Trigger's Arming (milestone 10, spec #387, ADR 0042):
//! the fingerprint of the texts it accepted and the state those texts, the
//! file and the Arming put the trigger in.

use serde::Serialize;

/// One of the texts an Arming accepts: its role (`trigger`, `template`,
/// `skill`, `script`), its path in the repository and the text itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmingText {
    pub role: String,
    pub path: String,
    pub text: String,
}

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

/// What ends each field in the hashed bytes: `0xff` is never part of UTF-8
/// text, so two lists of fields never hash the same bytes by moving a
/// character from one field to the next.
const FIELD_END: u8 = 0xff;

/// FNV-1a, 64 bits, over `bytes`.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// The short stable hash of an ordered list of texts, 16 lowercase
/// hexadecimal digits. Not a security measure: the texts themselves are
/// compared. It only lets an arm request say which texts the user read.
pub fn fingerprint(texts: &[ArmingText]) -> String {
    let mut bytes: Vec<u8> = Vec::new();
    for text in texts {
        for field in [&text.role, &text.path, &text.text] {
            bytes.extend_from_slice(field.as_bytes());
            bytes.push(FIELD_END);
        }
    }
    format!("{:016x}", fnv1a64(&bytes))
}

/// Where a Trigger stands on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum TriggerState {
    /// Never armed here, or disarmed.
    Unarmed,
    /// Armed, and nothing it accepted has changed.
    Armed,
    /// Armed once, and something it accepted changed: nothing runs until it
    /// is armed again.
    NeedsReview,
    /// The file has errors: it is not checked and cannot be armed.
    Invalid,
    /// The file is gone; its Arming row and history stay.
    Removed,
}

/// The Arming of a trigger as the state rule reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmedTexts {
    /// The trigger's file is gone and its Arming was flagged.
    pub removed: bool,
    pub texts: Vec<ArmingText>,
}

/// The state of a trigger. `file_exists` and `valid` are about its file now,
/// `armed` is its Arming (if it has a row) and `current` the texts an Arming
/// would accept now. An armed trigger whose file became invalid is
/// `Invalid`; once fixed it is `Armed` again only if every text is what was
/// armed, else `NeedsReview`.
pub fn trigger_state(
    file_exists: bool,
    valid: bool,
    armed: Option<&ArmedTexts>,
    current: &[ArmingText],
) -> TriggerState {
    if !file_exists {
        return if armed.is_some() {
            TriggerState::Removed
        } else {
            TriggerState::Unarmed
        };
    }
    let armed = armed.filter(|armed| !armed.removed);
    if !valid {
        return TriggerState::Invalid;
    }
    match armed {
        None => TriggerState::Unarmed,
        Some(armed) if armed.texts == current => TriggerState::Armed,
        Some(_) => TriggerState::NeedsReview,
    }
}
