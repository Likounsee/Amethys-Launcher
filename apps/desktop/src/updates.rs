//! Cryptographic trust primitives for in-app updates.
//!
//! The updater trusts only manifests authenticated by the embedded Minisign
//! public key. Release hosting and HTTPS are transport, never the trust root.
//! The corresponding secret key must remain in GitHub Actions secrets only.

use minisign_verify::{PublicKey, Signature};

/// Minisign's encoded Ed25519 public-key payload (the second line of
/// amethys-public.pub). This value is public and safe to ship with the client.
const UPDATE_PUBLIC_KEY_BASE64: &str = "RWTHF/zB6RDqpJfrbtEi9YdzKxGPAiBt7vudj+sFipDJf+iM8B3XoOzf";

/// Verify the exact manifest bytes against a detached Minisign signature.
///
/// The signature must be the complete textual .minisig file, including its
/// untrusted/trusted comment lines. No parsed manifest field is trusted before
/// this function succeeds.
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    signature_text: &str,
) -> Result<(), String> {
    let public_key = PublicKey::from_base64(UPDATE_PUBLIC_KEY_BASE64).map_err(|error| {
        crate::locale::tf(
            "updates.embedded_update_public_key_is_invalid",
            &[("error", &(error).to_string())],
        )
    })?;
    let signature = Signature::decode(signature_text).map_err(|error| {
        crate::locale::tf(
            "updates.update_signature_is_malformed",
            &[("error", &(error).to_string())],
        )
    })?;

    public_key
        .verify(manifest_bytes, &signature, false)
        .map_err(|_| "updates.update_manifest_signature_verification_failed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_public_key_is_valid_minisign_key() {
        assert!(PublicKey::from_base64(UPDATE_PUBLIC_KEY_BASE64).is_ok());
    }

    #[test]
    fn rejects_malformed_signature_before_trusting_manifest() {
        let error = verify_manifest_signature(
            br#"{"schema":1,"version":"0.3.7"}"#,
            "not a Minisign signature",
        )
        .expect_err("malformed signatures must be rejected");
        assert!(error.contains("mal formée"));
    }

    #[test]
    fn rejects_empty_signature() {
        assert!(verify_manifest_signature(b"{}", "").is_err());
    }
}
