//! TOTP authenticator provisioning URI generation.
//!
//! The returned URI contains the shared secret. Callers must deliver it only
//! to the authenticated user during enrollment and must never log or persist it.

use std::fmt::Write;

use thiserror::Error;

use super::totp::{TotpAlgorithm, TotpDigits};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProvisioningError {
    #[error("TOTP issuer and account label must be non-empty and at most 256 bytes")]
    InvalidLabel,
    #[error("TOTP secret must be a 160-bit unpadded Base32 value")]
    InvalidSecret,
    #[error("TOTP period must be between 15 and 120 seconds")]
    InvalidPeriod,
}

/// Build a standards-compatible otpauth URI for a generated 160-bit TOTP secret.
///
/// The URI is sensitive because it embeds the shared secret. Do not include it
/// in logs, telemetry, audit events, or persistent enrollment records.
pub fn build_otpauth_uri(
    issuer: &str,
    account_label: &str,
    secret_base32: &str,
    period_seconds: u64,
    algorithm: TotpAlgorithm,
    digits: TotpDigits,
) -> Result<String, ProvisioningError> {
    if issuer.trim().is_empty()
        || account_label.trim().is_empty()
        || issuer.len() > 256
        || account_label.len() > 256
    {
        return Err(ProvisioningError::InvalidLabel);
    }

    if secret_base32.len() != 32
        || !secret_base32
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || (b'2'..=b'7').contains(&byte))
    {
        return Err(ProvisioningError::InvalidSecret);
    }

    if !(15..=120).contains(&period_seconds) {
        return Err(ProvisioningError::InvalidPeriod);
    }

    let algorithm_name = match algorithm {
        TotpAlgorithm::Sha1 => "SHA1",
        TotpAlgorithm::Sha256 => "SHA256",
        TotpAlgorithm::Sha512 => "SHA512",
    };
    let digit_count = match digits {
        TotpDigits::Six => 6,
        TotpDigits::Eight => 8,
    };

    let label = format!(
        "{}:{}",
        percent_encode(issuer),
        percent_encode(account_label)
    );
    let encoded_issuer = percent_encode(issuer);

    Ok(format!(
        "otpauth://totp/{label}?secret={secret_base32}&issuer={encoded_issuer}&algorithm={algorithm_name}&digits={digit_count}&period={period_seconds}"
    ))
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            write!(&mut encoded, "%{byte:02X}").expect("writing to String cannot fail");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::{ProvisioningError, build_otpauth_uri};
    use crate::mfa::totp::{TotpAlgorithm, TotpDigits};

    const SECRET: &str = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP";

    #[test]
    fn builds_authenticator_uri_with_expected_parameters() {
        let uri = build_otpauth_uri(
            "Amethys",
            "player@example.test",
            SECRET,
            30,
            TotpAlgorithm::Sha1,
            TotpDigits::Six,
        )
        .expect("valid provisioning details");

        assert_eq!(
            uri,
            "otpauth://totp/Amethys:player%40example.test?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Amethys&algorithm=SHA1&digits=6&period=30"
        );
    }

    #[test]
    fn percent_encodes_label_components_independently() {
        let uri = build_otpauth_uri(
            "Amethys Studio",
            "joueur:été",
            SECRET,
            45,
            TotpAlgorithm::Sha256,
            TotpDigits::Eight,
        )
        .expect("valid provisioning details");

        assert!(uri.starts_with(
            "otpauth://totp/Amethys%20Studio:joueur%3A%C3%A9?secret="
        ));
        assert!(uri.contains("&issuer=Amethys%20Studio&algorithm=SHA256&digits=8&period=45"));
    }

    #[test]
    fn rejects_invalid_secret_labels_and_periods() {
        assert_eq!(
            build_otpauth_uri(
                "Amethys",
                "player",
                "invalid",
                30,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
            ),
            Err(ProvisioningError::InvalidSecret)
        );
        assert_eq!(
            build_otpauth_uri(
                " ",
                "player",
                SECRET,
                30,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
            ),
            Err(ProvisioningError::InvalidLabel)
        );
        assert_eq!(
            build_otpauth_uri(
                "Amethys",
                "player",
                SECRET,
                10,
                TotpAlgorithm::Sha1,
                TotpDigits::Six,
            ),
            Err(ProvisioningError::InvalidPeriod)
        );
    }
}
