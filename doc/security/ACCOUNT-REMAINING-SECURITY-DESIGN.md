# Remaining account security work

This document records the implementation constraints for the account capabilities that are deliberately not exposed yet. It is not a claim that these capabilities are implemented.

## 1. Durable transactional email outbox

**Implemented** in migration `0014` and `mail_outbox.rs`.

### Implemented behavior
- Proof creation and outbox insertion occur in the same PostgreSQL transaction for registration verification, verification resend, password reset and email change.
- The token is encrypted with XChaCha20-Poly1305 using a dedicated mail key ring and a row-specific associated-data context. The database stores only the token hash in proof tables and encrypted token material in the outbox.
- Workers claim batches of at most five with `FOR UPDATE SKIP LOCKED`, a 90-second lease, and bounded retry scheduling. Expired leases are recoverable after process failure.
- Transient SMTP failures retry with bounded exponential backoff; permanent failures and exhausted attempts are dead-lettered. Delivered/dead payloads are erased; terminal metadata is purged in bounded batches after 30 days.
- The service starts a continuous worker and also kicks a bounded batch after each public email request. Multiple replicas may run workers concurrently.
- The account ID is attached to each row with `ON DELETE CASCADE`, so a future account purge removes queued mail for that account.
- Delivery is at-least-once. A crash after SMTP acceptance but before acknowledgement can cause duplicate mail; each proof remains single-use.

### Remaining operational work
- Provision `ACCOUNT_MAIL_ENCRYPTION_KEYS` and `ACCOUNT_MAIL_ENCRYPTION_ACTIVE_KEY_VERSION` independently from MFA keys using a secret manager.
- Monitor pending age, retry volume and dead-letter counts; validate SMTP delivery and key rotation in staging.
- The current key ring is injected through environment configuration. A cloud KMS/secret-manager provider adapter and automated re-encryption/retirement workflow are not implemented.

### Implementation and verification coverage
- Registration, verification resend, password reset and email-change domain flows insert the outbox row in the same PostgreSQL transaction as the proof.
- Unit tests cover key-version rotation, row-bound associated data and cross-protocol ciphertext rejection.
- The desktop HTTP E2E flow exercises verification, email change and password reset through the outbox, then checks delivered status and encrypted-payload erasure.
- The E2E suite also inserts an already-expired proof and verifies that the worker dead-letters it, erases its ciphertext and does not send it.
- PostgreSQL CI checks the migration and restricted runtime-role access. Real SMTP provider behavior, process-kill recovery and multi-replica contention still require staging/operational validation.
- The worker uses bounded exponential backoff without jitter, a 12-attempt ceiling, bounded cleanup, generic error codes and no secret-bearing logs. At-least-once SMTP delivery can produce duplicate messages after an acknowledgement crash.

## 2. WebAuthn / passkeys

The database already has a `webauthn_credentials` table and the MFA model reserves WebAuthn challenge purposes. This is schema preparation only; no WebAuthn registration or assertion route is currently supported.

### Ceremony requirements
- Use a maintained Rust WebAuthn implementation rather than hand-implementing CBOR, COSE, authenticator data or signature verification.
- Configure RP ID and allowed origins explicitly at deployment. Reject wildcard origins, insecure non-local origins, origin/RP-ID mismatches and cross-origin ceremonies.
- Require user verification for account authentication and sensitive credential-management ceremonies.
- Use server-generated, high-entropy, short-lived, single-use challenges. Persist only challenge hashes and consume them atomically with credential/session changes.
- Registration must bind the credential to the authenticated account, enforce the RP ID/origin, validate user presence and verification, and store the public key and credential metadata only.
- Assertion must verify the signature, challenge, origin, RP ID, user handle and credential ownership before issuing a session. Challenge consumption and session creation must share one transaction.
- Treat signature counters as a risk signal rather than assuming every synced passkey has a strictly increasing global counter. Handle backup eligibility and backup state explicitly.
- Start with self-attestation / no attestation trust requirement unless product security policy explicitly needs authenticator provenance. Do not accept attestation formats implicitly.
- Provide credential listing, rename and revocation. Protect last-factor removal and ensure recovery codes remain available.
- Add browser and platform tests for Windows Hello, platform authenticators, roaming security keys and synced passkeys before advertising support.

### Required configuration and tests
- Explicit RP ID, allowed-origin list and deployment-specific HTTPS checks.
- Replay, expired challenge, wrong origin, wrong RP ID, wrong user handle, invalid signature, credential ownership and concurrent consumption tests.
- Backup-eligible / backup-state behavior and counter anomalies.
- No raw challenge, private authenticator material or sensitive assertion payload in logs.

## 3. Account deletion and retention

The account status model already reserves `deletion_pending` and `deleted`, but no deletion API or purge worker is implemented.

Implementation is blocked on explicit product and operational decisions; do not silently choose a retention policy in code.

Decisions required before implementation:
- Whether deletion has a grace period and how a user cancels it.
- Whether recent MFA and password reauthentication are both required.
- How security events and abuse-prevention evidence are retained, pseudonymized or erased.
- How backups expire and how restoration re-applies deletion tombstones.
- Treatment of legal holds and any future payment, tax or transaction records.
- Whether account identifiers are anonymized or irreversibly deleted after the retention window.
- What happens to sessions, MFA credentials, recovery proofs, linked-platform identities and local launcher data.

### Safe lifecycle once policy is approved
- Request deletion under recent MFA; atomically mark the account `deletion_pending`, revoke all sessions and invalidate every pending proof.
- Send a confirmation notification without exposing deletion state to unauthenticated callers.
- Allow cancellation only during the approved grace period with fresh authentication.
- After the grace period, run an idempotent, bounded purge/anonymization worker that honors legal holds and preserves only records the approved policy requires.
- Retain a deletion tombstone long enough to prevent stale backups or retries from resurrecting the account.

## 4. External KMS and key rotation

Current TOTP secrets and refresh receipts use an in-process versioned key ring configured through environment variables. External KMS integration and automated re-encryption are not implemented.

Before production:
- Introduce a provider abstraction with explicit key IDs, encrypt/decrypt permissions and rotation metadata.
- Keep the data-encryption key separate from database credentials and SMTP secrets.
- Support dual-read during rotation and active-key-only writes.
- Add a resumable, bounded re-encryption job for TOTP seeds and any encrypted outbox payloads.
- Refuse startup or sensitive operations when required keys are missing; never silently generate replacement keys.
- Test backup/restore with old key versions and prove that key retirement is blocked while ciphertext still depends on that version.

## Delivery order

1. External KMS/secret-manager provider abstraction and resumable key rotation for TOTP and mail-outbox ciphertext.
2. WebAuthn/passkeys (after RP/origin policy and platform test matrix are approved).
3. Account deletion lifecycle (after retention and legal-hold policy is explicitly approved).

The durable outbox is implemented but still requires staging validation and operational monitoring. Until the remaining acceptance checklists are complete, KMS-backed key management, WebAuthn/passkeys and account deletion must remain described as planned, not supported.
