# Oracle Cloud SMTP relay — preparation runbook

Status: preparation only. No Oracle VM, domain, DNS record, public IP, SMTP credentials or TCP 25 exception exists yet.

## Responsibility boundary

The Oracle VM is an SMTP relay, not an Amethys application server. It must not host the account API, PostgreSQL, profile assets, game sessions or backups. The home-hosted account-server generates messages and stores one-time proofs in its encrypted PostgreSQL outbox. It submits only the email message to this relay.

## Planned network flow

`home account-server → outbound TCP 587 + STARTTLS + SMTP AUTH → Oracle Postfix submission service → outbound TCP 25 → recipient MX`

- Home → Oracle is an outbound connection from the home network. No port-forwarding rule is needed on the home router.
- The application uses `SMTP_RELAY_HOST`, `SMTP_RELAY_PORT=587`, `SMTP_RELAY_USERNAME` and `SMTP_RELAY_PASSWORD`.
- Oracle listens for authenticated submission on TCP 587. Do not expose unauthenticated relay access.
- Oracle makes outbound TCP 25 connections to destination MX servers. TCP 25 is not the application submission port.
- The rest of Amethys traffic never passes through this VM.

A WireGuard link can later be added if a private-only SMTP submission endpoint is desired. It is not required for the initial design: authenticated SMTP AUTH over mandatory STARTTLS is the baseline. If WireGuard is introduced, bind submission to its private interface and make the home server initiate the tunnel.

## Before provisioning

1. Create the Oracle Compute VM only after confirming Free Tier availability, region capacity, storage and resource quotas.
2. Reserve a stable public IP if available.
3. Acquire the domain before choosing the final relay hostname and requesting a publicly trusted TLS certificate.
4. Choose a dedicated sender domain/subdomain and relay hostname; do not assume the website or API hostname is the mail hostname.
5. Check Oracle's current SMTP egress policy for the selected region/account. Oracle may block outbound TCP 25 by default. Follow Oracle's official process to request removal of the restriction if applicable. Do not attempt to bypass a provider block.
6. Do not configure production SPF/DKIM/DMARC until the sending domain and stable egress IP are known.

## Relay hardening requirements

Use a maintained Postfix package on a supported Linux image, kept patched. Configure a dedicated submission service on TCP 587 with:

- TLS required before AUTH (`smtpd_tls_security_level=encrypt`, `smtpd_tls_auth_only=yes`);
- SMTP AUTH required for relay permission, using a dedicated non-root service account and a long random password;
- anonymous authentication disabled;
- relay restrictions that reject all unauthenticated external recipients;
- `mynetworks` limited to loopback only unless a deliberately configured private VPN is used;
- a valid certificate whose SAN matches the relay hostname;
- rate limits, message-size limits, queue/disk monitoring and fail2ban or equivalent abuse controls;
- logs that retain delivery status and queue IDs but do not record message bodies or verification/reset tokens.

Do not use a permissive `mynetworks=0.0.0.0/0`, `permit_mynetworks` for all Internet sources, or a relay policy that accepts unauthenticated recipients. Keep TCP 25 inbound closed unless a separate inbound-mail use case is explicitly designed; this project only needs outbound delivery.

The Postfix SMTP client should use opportunistic TLS for remote MX delivery where supported. The destination MX decides whether it supports STARTTLS; the relay must not claim end-to-end TLS if the recipient server does not offer it.

## Example Postfix policy (adapt and review before deployment)

The following is a policy outline, not a complete drop-in configuration. Paths, certificate names, SASL backend and service overrides depend on the selected Linux distribution and package layout.

```ini
# main.cf — submission authentication and relay boundary
smtpd_tls_security_level = may
smtpd_tls_auth_only = yes
smtpd_sasl_auth_enable = yes
smtpd_sasl_security_options = noanonymous
smtpd_relay_restrictions = permit_sasl_authenticated, reject
smtpd_recipient_restrictions = permit_sasl_authenticated, reject
mynetworks = 127.0.0.0/8 [::1]/128
smtp_tls_security_level = may
disable_vrfy_command = yes
smtpd_helo_required = yes
message_size_limit = 10485760
```

The dedicated `submission` service in `master.cf` must override the listener to require TLS, enable SASL, disable anonymous access and apply the authenticated-only relay policy. Configure the chosen SASL backend and certificate paths, then test from an external host that:
- unauthenticated submission is rejected;
- AUTH is unavailable until STARTTLS succeeds;
- authenticated submission succeeds;
- attempts to relay without authentication fail;
- only the intended sender identity is accepted if sender-login mapping is configured.

## DNS and deliverability

After the domain and egress IP are final:
- publish SPF authorizing the relay's actual outbound IP;
- configure DKIM signing on the relay and publish its public key;
- publish DMARC with a cautious monitoring policy first, then strengthen it after reviewing reports;
- configure the relay's EHLO identity and matching PTR/reverse DNS if Oracle allows it;
- verify forward-confirmed reverse DNS and sender alignment;
- test delivery to multiple providers and monitor reputation, deferrals and bounces.

An Oracle VM IP is not automatically suitable for bulk or transactional email. A successful SMTP queue acceptance does not guarantee inbox placement. Start with low-volume transactional mail and monitor delivery.

## Home server configuration (when ready)

Inject the following through the protected deployment environment or secret manager. Never commit actual credentials:

```dotenv
SMTP_RELAY_HOST=smtp.<your-domain>
SMTP_RELAY_PORT=587
SMTP_RELAY_USERNAME=amethys-relay
SMTP_RELAY_PASSWORD=<long-random-secret>
ACCOUNT_SMTP_FROM=Amethys <no-reply@<your-domain>>
```

The existing Rust mailer requires TLS: implicit TLS on port 465 or mandatory STARTTLS on other ports. Port 587 is the intended submission port. Keep the existing encrypted mail outbox enabled so temporary relay outages are retried from the home PostgreSQL queue.

## Acceptance checks

- [ ] Oracle's TCP 25 egress restriction is explicitly cleared or confirmed absent.
- [ ] Oracle inbound TCP 587 is protected by TLS and SMTP AUTH; no open relay is possible.
- [ ] Home account-server can connect outbound to the relay on TCP 587 without any home-router port forwarding.
- [ ] Oracle can reach external recipient MX servers on TCP 25.
- [ ] SPF, DKIM and DMARC align for a real test message.
- [ ] Temporary SMTP errors are retried by the home outbox; dead letters are observable.
- [ ] Relay queue, disk, delivery deferrals, bounces and security events are monitored.
- [ ] A relay outage does not stop account creation from persisting its encrypted outbox message; delivery resumes when the relay returns.
