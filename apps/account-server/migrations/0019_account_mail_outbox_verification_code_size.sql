-- Six-digit verification codes have a shorter plaintext than the legacy
-- random bearer proofs. XChaCha20-Poly1305 stores format byte + 24-byte nonce
-- + ciphertext + 16-byte tag, so a six-byte code produces 47 bytes.
-- Keep the previous minimum for password-reset and email-change proofs.
ALTER TABLE account_mail_outbox
    DROP CONSTRAINT account_mail_outbox_encrypted_token_check;

ALTER TABLE account_mail_outbox
    ADD CONSTRAINT account_mail_outbox_encrypted_token_check
    CHECK (
        encrypted_token IS NULL
        OR (
            message_kind = 'verification'
            AND octet_length(encrypted_token) BETWEEN 47 AND 256
        )
        OR (
            message_kind IN ('password_reset', 'email_change')
            AND octet_length(encrypted_token) BETWEEN 73 AND 256
        )
    );
