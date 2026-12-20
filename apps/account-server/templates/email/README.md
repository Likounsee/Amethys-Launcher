# Amethys Launcher localized email templates

The design is aligned with `website/styles.css` and `doc/asset/logo.svg`: `#0D0A11` background, `#191420` panels, `#211829` elevated surfaces, `#E45BD4` pink, `#9B63E9` violet, and `#66DFB5` mint accent. Email-safe text wordmark and crystal-inspired monogram; system fonts; presentation tables and inline styles; no JavaScript, external font, or remote image dependency.

## Generate the templates

Run:

```sh
python3 apps/account-server/templates/email/generate.py
```

This creates **78 localized HTML templates** (6 message types × 13 locale tags) in locale-specific folders. Locale tags and fallback language mappings match `apps/desktop/languages/locales.json` exactly:
fr-FR, fr-BE, fr-CH, fr-CA, en-US, en-GB, en-CA, es-ES, es-MX, de-DE, de-CH, it-IT, pt-BR. Regional variants currently inherit their language translation and can be refined independently later.

## Message semantics and placeholders

- `01-account-verification.html`: six-digit code entered in Launcher; 5-minute expiry; `{{verification_code}}`.
- `02-password-reset.html`: secure reset link; 30-minute expiry; `{{reset_url}}`.
- `03-email-change.html`: one-time code; 30-minute expiry; `{{verification_code}}`.
- `04-new-device.html`: `{{device_name}}`, `{{operating_system}}`, `{{login_date}}`, `{{location}}`.
- `05-security-alert.html`: `{{event_title}}`, `{{event_date}}`, `{{event_details}}`, `{{recommended_action}}`.
- `06-important-notification.html`: `{{notification_title}}`, `{{notification_body}}`, `{{action_url}}`, `{{action_label}}`.

Always HTML-escape dynamic text. Validate action/reset URLs against trusted account-service origins. Never log codes, tokens, or rendered bodies.

## Integration status

The first integration step is now wired into `AccountMailer`: verification, password reset, and email-change messages are sent as `multipart/alternative` (plain text + branded inline HTML), using the website palette and HTML-escaped dynamic values. Existing SMTP transport and encrypted PostgreSQL outbox/retry behavior are unchanged. The current Rust renderer uses French copy; per-account locale resolution is still pending because the delivery boundary/outbox does not yet carry a locale. The six-language catalog and 13 regional locale mappings are assets only until that preference is persisted and passed to delivery. New-device, security-alert, and important-notification templates are also assets only and are not yet backed by event producers.

Designed for Gmail, Outlook, and Apple Mail; test actual clients before production rollout.
