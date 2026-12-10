# Remaining account security work

This document records the implementation constraints for the account capabilities that are deliberately not exposed yet. It is not a claim that these capabilities are implemented.

## 1. Durable transactional email outbox

**Implemented** in migration `0014` and `mail_outbox.rs`.

### Implemented behavior
- Proof creation and outbox insertion occur in the same PostgreSQL transaction for registration verification, verification resend, password reset and email change.
- The token is encrypted with XChaCha20-Poly1305 using a dedicated mail key ring and a row-specific associated-data context. The database stores only the token hash in proof tables and encrypted token material in the outbox.
- Workers claim batches of at most 20 with `FOR UPDATE SKIP LOCKED`, a 90-second lease, and bounded retry scheduling. Expired leases are recoverable after process failure.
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

**Implemented** in `webauthn.rs`, migration `0015_webauthn_ceremony_state.sql` and the account HTTP API. The service uses `webauthn-rs 0.5.5`; CBOR, COSE and signature verification are not hand-implemented.

### Implemented behavior
- Explicit RP ID, exact HTTPS origin and RP display name are required together. Partial configuration fails startup; absent configuration disables the feature. HTTP is accepted only for localhost development.
- Registration and assertion ceremonies are generated and verified by `webauthn-rs`. Their serialized state is stored only in a private PostgreSQL challenge row, expires after five minutes, and is consumed once. It is never sent to or stored by the client.
- Registration requires an authenticated session with recent MFA, binds the credential to the account UUID, excludes existing credentials, validates the response and stores only public credential material.
- Passkey login is an alternative second factor after password verification. It remains bound to the existing five-minute password challenge and opaque pre-authentication token. The verifier requires user verification, updates stored counter/backup state and consumes sibling challenges in the same transaction as session creation.
- The raw WebAuthn credential ID is stored in the credential table; the public key and library metadata are serialized in its public-key field. Private authenticator keys are never stored.
- Authenticated endpoints support enrollment begin/finish, metadata listing and revocation. The final TOTP factor is deliberately retained as the fallback for the current password-login flow; a passkey cannot silently remove that fallback.
- Challenge state is cleared in bounded batches after expiry/consumption. Attempts are bounded and invalid assertions do not leave unlimited reusable challenges.
- Desktop account-client methods, OpenAPI and deployment documentation are present.

### Remaining validation
- A software-authenticator integration suite still needs to exercise complete passkey registration/assertion, replay, invalid origin/RP ID, invalid signature, user-handle mismatch and concurrent challenge consumption. The available soft authenticator does not implement the user-verification and resident-key capabilities required by the passkey policy, so it is not used as a misleading substitute.
- Staging/browser validation is still required for Windows Hello, platform authenticators, roaming security keys and synced passkeys. Do not advertise platform-wide compatibility until this matrix passes.
- Verify synced passkey counter anomalies and backup-state behavior on real providers.
- The final TOTP fallback factor remains mandatory until passwordless login and recovery policy are separately designed.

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

**Application-level key rotation is implemented** in `key_rotation.rs`. The service loads an active key plus retiring versions, then a background worker re-encrypts TOTP seeds and pending email-outbox payloads in bounded batches of 100 using `FOR UPDATE SKIP LOCKED`. Unknown key versions or failed authentication leave the affected ciphertext intact; refresh receipts remain on their previous key until their maximum 24-hour TTL expires.

**HashiCorp Vault Transit unwrap support is implemented** in `config.rs`. With `ACCOUNT_KEY_PROVIDER=vault-transit`, the service unwraps versioned 256-bit TOTP and mail-outbox data-encryption keys during startup. The provider uses TLS with system trust roots, rejects non-loopback HTTP, disables redirects, bounds request/response sizes and timeouts, sends the Vault token only in the authentication header, and zeroizes token/plaintext buffers. The account workload needs only `update` permission on the relevant `transit/decrypt/<key>` path; it does not need permission to rotate or encrypt the master key. The environment-hex provider remains available for development and backward compatibility.

### Remaining KMS work
- AWS KMS and Azure Key Vault adapters are not implemented; Vault Transit is the first concrete provider.
- DEK generation/wrapping and secret-manager publication remain operator-managed. The service unwraps ciphertexts but does not write new wrapped values back to the secret manager.
- Choose a workload identity/Vault Agent auto-auth method and inject a short-lived token; do not bake Vault tokens into deployment manifests or images.
- Configure and test the Vault CA trust chain on each supported deployment platform.
- Keep old Vault Transit key versions available for decrypting wrapped DEKs. App-level DEK rotation is separate: add a new wrapped app-key version, make it active, let the bounded worker migrate database ciphertext, and remove old versions only after checking backups and all replicas.
- Test Vault outage, revoked token, denied policy, old Transit key versions, restore and app-key rotation in staging.
- Add operational metrics/alerts for remaining ciphertext by app key version and rotation backlog.

## Delivery order

1. Validate Vault Transit startup unwrap, CA trust, policy and app-key rotation in staging; add AWS/Azure adapters only if deployment requirements justify them.
2. Add software-authenticator integration tests and validate passkey compatibility on the supported browser/platform matrix.
3. Account deletion lifecycle (after retention and legal-hold policy is explicitly approved).

The durable outbox is implemented but still requires staging validation and operational monitoring. Vault Transit key unwrapping and the passkey API are implemented but still require their staging acceptance checks before broad production enablement. Account deletion remains unsupported until the retention and legal-hold policy is approved.
