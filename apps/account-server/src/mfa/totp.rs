//! RFC 6238 TOTP generation and verification.
//!
//! Persistence, replay prevention and rate limiting belong to the application
//! service. Verification returns the matched time step so callers can consume
//! it atomically in PostgreSQL.

use hmac::{Hmac, Mac};
// SHA-1 is retained only as the keyed HMAC primitive required by RFC 6238
// interoperability. It is never used as an unkeyed digest for passwords,
// tokens, signatures, or stored sensitive data; collision attacks against
// plain SHA-1 do not translate into a practical HMAC-SHA1 forgery.
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use subtle::{ConditionallySelectable, ConstantTimeEq};
use thiserror::Error;
use zeroize::Zeroizing;

const MIN_PERIOD_SECONDS: u64 = 15;
const MAX_PERIOD_SECONDS: u64 = 120;
const MAX_ACCEPTED_WINDOW: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotpAlgorithm {
    Sha1,
    Sha256,
    Sha512,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotpDigits {
    Six,
    Eight,
}

impl TotpDigits {
    const fn value(self) -> u32 {
        match self {
            Self::Six => 6,
            Self::Eight => 8,
        }
    }

    const fn width(self) -> usize {
        self.value() as usize
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TotpError {
    #[error("TOTP secret cannot be empty")]
    EmptySecret,
    #[error("TOTP period must be between 15 and 120 seconds")]
    InvalidPeriod,
    #[error("TOTP verification window must not exceed 2 steps")]
    InvalidWindow,
}

/// Generate a TOTP value for an explicit time step.
///
/// The caller is responsible for supplying a cryptographically random secret
/// and protecting it at rest. This function never logs or persists the secret.
pub fn generate_code(
    secret: &[u8],
    time_step: u64,
    algorithm: TotpAlgorithm,
    digits: TotpDigits,
) -> Result<String, TotpError> {
    if secret.is_empty() {
        return Err(TotpError::EmptySecret);
    }

    let counter = time_step.to_be_bytes();
    // The keyed digest is derived from the TOTP secret; clear its heap buffer
    // as soon as dynamic truncation has finished.
    let digest = Zeroizing::new(match algorithm {
        TotpAlgorithm::Sha1 => {
            let mut mac =
                Hmac::<Sha1>::new_from_slice(secret).expect("HMAC accepts keys of every length");
            mac.update(&counter);
            mac.finalize().into_bytes().to_vec()
        }
        TotpAlgorithm::Sha256 => {
            let mut mac =
                Hmac::<Sha256>::new_from_slice(secret).expect("HMAC accepts keys of every length");
            mac.update(&counter);
            mac.finalize().into_bytes().to_vec()
        }
        TotpAlgorithm::Sha512 => {
            let mut mac =
                Hmac::<Sha512>::new_from_slice(secret).expect("HMAC accepts keys of every length");
            mac.update(&counter);
            mac.finalize().into_bytes().to_vec()
        }
    });

    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let binary = (u32::from(digest[offset] & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    let modulus = 10_u32.pow(digits.value());
    let otp = binary % modulus;

    Ok(format!("{otp:0width$}", width = digits.width()))
}

/// Verify a submitted code and return the matched time step.
///
/// Each candidate code is compared in constant time, and the complete accepted
/// window is evaluated before returning so the matching time-step position is
/// not exposed by an early return. A successful result must be persisted with
/// an atomic `last_accepted_step < matched_step` condition to prevent replay.
pub fn verify_code(
    secret: &[u8],
    submitted_code: &str,
    unix_time_seconds: u64,
    period_seconds: u64,
    algorithm: TotpAlgorithm,
    digits: TotpDigits,
    accepted_window: u8,
) -> Result<Option<u64>, TotpError> {
    if secret.is_empty() {
        return Err(TotpError::EmptySecret);
    }
    if !(MIN_PERIOD_SECONDS..=MAX_PERIOD_SECONDS).contains(&period_seconds) {
        return Err(TotpError::InvalidPeriod);
    }
    if accepted_window > MAX_ACCEPTED_WINDOW {
        return Err(TotpError::InvalidWindow);
    }
    if submitted_code.len() != digits.width()
        || !submitted_code.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Ok(None);
    }

    let current_step = unix_time_seconds / period_seconds;
    let first_step = current_step.saturating_sub(u64::from(accepted_window));
    let last_step = current_step.saturating_add(u64::from(accepted_window));

    let mut matched = subtle::Choice::from(0);
    let mut matched_step = 0_u64;
    for step in first_step..=last_step {
        let expected = generate_code(secret, step, algorithm, digits)?;
        let is_match = expected.as_bytes().ct_eq(submitted_code.as_bytes());
        matched_step = u64::conditional_select(&matched_step, &step, is_match);
        matched |= is_match;
    }

    if bool::from(matched) {
        Ok(Some(matched_step))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{TotpAlgorithm, TotpDigits, TotpError, generate_code, verify_code};

    const SHA1_SECRET: &[u8] = b"12345678901234567890";
    const SHA256_SECRET: &[u8] = b"12345678901234567890123456789012";
    const SHA512_SECRET: &[u8] =
        b"1234567890123456789012345678901234567890123456789012345678901234";

    #[test]
    fn matches_rfc_6238_sha1_vectors() {
        let vectors = [
            (59, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
            (20_000_000_000, "65353130"),
        ];

        for (timestamp, expected) in vectors {
            let actual = generate_code(
                SHA1_SECRET,
                timestamp / 30,
                TotpAlgorithm::Sha1,
                TotpDigits::Eight,
            )
            .expect("valid TOTP input");
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn matches_rfc_6238_sha256_vectors() {
        let vectors = [
            (59, "46119246"),
            (1_111_111_109, "68084774"),
            (1_111_111_111, "67062674"),
            (1_234_567_890, "91819424"),
            (2_000_000_000, "90698825"),
            (20_000_000_000, "77737706"),
        ];

        for (timestamp, expected) in vectors {
            let actual = generate_code(
                SHA256_SECRET,
                timestamp / 30,
                TotpAlgorithm::Sha256,
                TotpDigits::Eight,
            )
            .expect("valid TOTP input");
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn matches_rfc_6238_sha512_vectors() {
        let vectors = [
            (59, "90693936"),
            (1_111_111_109, "25091201"),
            (1_111_111_111, "99943326"),
            (1_234_567_890, "93441116"),
            (2_000_000_000, "38618901"),
            (20_000_000_000, "47863826"),
        ];

        for (timestamp, expected) in vectors {
            let actual = generate_code(
                SHA512_SECRET,
                timestamp / 30,
                TotpAlgorithm::Sha512,
                TotpDigits::Eight,
            )
            .expect("valid TOTP input");
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn verifies_current_step_and_configured_clock_window() {
        let secret = b"amethys-test-secret";
        let code =
            generate_code(secret, 100, TotpAlgorithm::Sha1, TotpDigits::Six).expect("valid secret");

        assert_eq!(
            verify_code(
                secret,
                &code,
                100 * 30 + 2,
                30,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
                1,
            )
            .expect("valid verification"),
            Some(100)
        );
    }

    #[test]
    fn verifies_previous_and_next_steps_without_changing_the_returned_step() {
        let secret = b"amethys-window-test-secret";
        for step in [99_u64, 101_u64] {
            let code = generate_code(secret, step, TotpAlgorithm::Sha1, TotpDigits::Six)
                .expect("valid secret");
            assert_eq!(
                verify_code(
                    secret,
                    &code,
                    100 * 30,
                    30,
                    TotpAlgorithm::Sha1,
                    TotpDigits::Six,
                    1,
                )
                .expect("valid verification"),
                Some(step)
            );
        }
    }

    #[test]
    fn rejects_malformed_codes_without_crypto_comparison() {
        assert_eq!(
            verify_code(
                SHA1_SECRET,
                "12x456",
                3_000,
                30,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
                1,
            )
            .expect("valid verification parameters"),
            None
        );
    }

    #[test]
    fn rejects_empty_secrets_invalid_periods_and_large_windows() {
        assert_eq!(
            generate_code(&[], 1, TotpAlgorithm::Sha1, TotpDigits::Six),
            Err(TotpError::EmptySecret)
        );
        assert_eq!(
            verify_code(
                SHA1_SECRET,
                "123456",
                3_000,
                5,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
                1,
            ),
            Err(TotpError::InvalidPeriod)
        );
        assert_eq!(
            verify_code(
                SHA1_SECRET,
                "123456",
                3_000,
                30,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
                3,
            ),
            Err(TotpError::InvalidWindow)
        );
    }
}
