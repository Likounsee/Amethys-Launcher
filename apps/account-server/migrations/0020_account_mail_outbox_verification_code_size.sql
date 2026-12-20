-- Six-digit verification codes use a shorter encrypted payload than
-- password-reset and email-change bearer proofs. Preserve the legacy minimum
-- for those longer proof types while allowing the 47-byte verification code.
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
