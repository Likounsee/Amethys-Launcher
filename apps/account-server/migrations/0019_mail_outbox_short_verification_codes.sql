-- Six-digit email verification codes encrypt to 47 bytes with the
-- version byte, XChaCha20 nonce, and authentication tag. The previous
-- minimum (73 bytes) only accommodated the longer link-based tokens.
ALTER TABLE account_mail_outbox
    DROP CONSTRAINT account_mail_outbox_encrypted_token_check;

ALTER TABLE account_mail_outbox
    ADD CONSTRAINT account_mail_outbox_encrypted_token_check
    CHECK (
        encrypted_token IS NULL
        OR octet_length(encrypted_token) BETWEEN 47 AND 256
    );
