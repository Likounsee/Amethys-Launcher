//! SMTP delivery for account ownership verification.
//!
//! The transport requires TLS (implicit TLS on port 465, STARTTLS otherwise)
//! and never logs message bodies or tokens.

use std::{sync::Arc, time::Duration};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
};
use thiserror::Error;
use url::Url;
use zeroize::Zeroizing;

#[derive(Debug, Error)]
pub enum MailerError {
    #[error("SMTP configuration is invalid")]
    InvalidConfiguration,
    #[error("SMTP message could not be constructed")]
    InvalidMessage,
    #[error("SMTP delivery failed")]
    Delivery,
}

/// Injectable delivery boundary so HTTP behavior can be tested without a live SMTP server.
#[async_trait::async_trait]
pub trait AccountMailDelivery: Send + Sync {
    async fn send_verification(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError>;

    async fn send_password_reset(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError>;

    async fn send_email_change(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError>;

    async fn send_notification(
        &self,
        recipient: &str,
        locale: &str,
        kind: &str,
    ) -> Result<(), MailerError>;
}

#[derive(Clone)]
pub struct AccountMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    sender: Mailbox,
    public_base_url: String,
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace("'", "&#39;")
}

fn email_copy(locale: &str, kind: &str, field: &str) -> String {
    let catalog: serde_json::Value =
        serde_json::from_str(include_str!("../templates/email/catalog.json"))
            .expect("bundled email catalog is valid JSON");
    let base = catalog["locales"][locale].as_str().unwrap_or("fr");
    catalog["messages"][base][kind][field]
        .as_str()
        .or_else(|| catalog["messages"]["fr"][kind][field].as_str())
        .unwrap_or("Amethys Launcher")
        .to_owned()
}

fn html_email(locale: &str, kind: &str, detail: &str) -> String {
    let title = email_copy(locale, kind, "title");
    let intro = email_copy(locale, kind, "intro");
    let label = email_copy(locale, kind, "label");
    let expiry = email_copy(locale, kind, "expiry");
    let warning = email_copy(locale, kind, "warning");
    let lang = if locale.len() == 5 { locale } else { "fr-FR" };
    format!(
        r#"<!doctype html><html lang="{}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"></head><body style="margin:0;padding:32px 12px;background:#0D0A11;color:#f5eff8;font-family:Arial,Helvetica,sans-serif"><table role="presentation" width="100%"><tr><td align="center"><table role="presentation" width="100%" style="max-width:560px;background:#191420;border:1px solid #34283d;border-radius:16px"><tr><td style="padding:30px 32px"><div style="font-size:13px;font-weight:bold;letter-spacing:2px;color:#E45BD4">◆ AMETHYS LAUNCHER</div><h1 style="font-size:25px;color:#fff">{}</h1><p style="color:#d4cbdc;line-height:1.65">{}</p><p style="color:#c9bdcf;font-size:13px">{}</p><div style="padding:20px;background:#211829;border:1px solid #493453;border-radius:12px;color:#fff;line-height:1.7">{}</div><p style="color:#c9bdcf;line-height:1.6">{}</p><p style="margin-top:22px;color:#9e91a8;font-size:12px">{}</p></td></tr></table></td></tr></table></body></html>"#,
        html_escape(lang),
        html_escape(&title),
        html_escape(&intro),
        html_escape(&label),
        detail,
        html_escape(&expiry),
        html_escape(&warning)
    )
}

fn alternative(
    sender: &Mailbox,
    recipient: Mailbox,
    subject: &str,
    text: String,
    html: String,
) -> Result<Message, MailerError> {
    Message::builder()
        .from(sender.clone())
        .to(recipient)
        .subject(subject)
        .multipart(
            MultiPart::alternative()
                .singlepart(SinglePart::plain(text))
                .singlepart(SinglePart::html(html)),
        )
        .map_err(|_| MailerError::InvalidMessage)
}

impl AccountMailer {
    pub fn from_values(
        host: &str,
        port: u16,
        username: &str,
        password: &str,
        sender: &str,
        public_base_url: &str,
    ) -> Result<Arc<Self>, MailerError> {
        let public_url =
            Url::parse(public_base_url).map_err(|_| MailerError::InvalidConfiguration)?;
        let secure_public_url = public_url.scheme() == "https"
            || (public_url.scheme() == "http"
                && matches!(
                    public_url.host_str(),
                    Some("localhost" | "127.0.0.1" | "[::1]")
                ));
        if host.is_empty()
            || !host.is_ascii()
            || host
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
            || username.is_empty()
            || password.is_empty()
            || port == 0
            || public_base_url.len() > 2048
            || !secure_public_url
            || !public_url.username().is_empty()
            || public_url.password().is_some()
            || public_url.query().is_some()
            || public_url.fragment().is_some()
            || public_base_url.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(MailerError::InvalidConfiguration);
        }

        let sender = sender
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidConfiguration)?;
        let credentials = Credentials::new(username.to_owned(), password.to_owned());
        let builder = if port == 465 {
            AsyncSmtpTransport::<Tokio1Executor>::relay(host)
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host)
        }
        .map_err(|_| MailerError::InvalidConfiguration)?
        .port(port)
        .credentials(credentials)
        .timeout(Some(Duration::from_secs(10)));
        let transport = builder.build();

        Ok(Arc::new(Self {
            transport,
            sender,
            public_base_url: public_url.to_string().trim_end_matches('/').to_owned(),
        }))
    }

    pub async fn send_password_reset(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        let recipient = recipient
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidMessage)?;
        let url = format!(
            "{}/reset-password.html#token={}",
            self.public_base_url,
            token.as_str()
        );
        let label = email_copy(locale, "reset", "label");
        let subject = email_copy(locale, "reset", "subject");
        let detail = format!(
            r#"<p><a href="{}" style="display:inline-block;padding:12px 18px;border-radius:8px;background:#E45BD4;color:#160f1c;text-decoration:none;font-weight:bold">{}</a></p>"#,
            html_escape(&url),
            html_escape(&label)
        );
        let html = html_email(locale, "reset", &detail);
        let text = format!(
            "{}\n\n{}\n{}\n\n{}\n{}\n",
            email_copy(locale, "reset", "intro"),
            label,
            url,
            email_copy(locale, "reset", "expiry"),
            email_copy(locale, "reset", "warning")
        );
        let message = alternative(&self.sender, recipient, &subject, text, html)?;
        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }

    pub async fn send_email_change(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        let recipient = recipient
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidMessage)?;
        let subject = email_copy(locale, "change", "subject");
        let detail = format!(
            r#"<div style="text-align:center;font-size:32px;font-weight:bold;letter-spacing:9px;color:#E45BD4">{}</div>"#,
            html_escape(token.as_str())
        );
        let html = html_email(locale, "change", &detail);
        let text = format!(
            "{}\n\n{}\n\n{}\n\n{}\n{}\n",
            email_copy(locale, "change", "intro"),
            email_copy(locale, "change", "label"),
            token.as_str(),
            email_copy(locale, "change", "expiry"),
            email_copy(locale, "change", "warning")
        );
        let message = alternative(&self.sender, recipient, &subject, text, html)?;
        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }

    pub async fn send_notification(
        &self,
        recipient: &str,
        locale: &str,
        kind: &str,
    ) -> Result<(), MailerError> {
        if !matches!(kind, "device" | "security" | "notice") {
            return Err(MailerError::InvalidMessage);
        }
        let recipient = recipient
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidMessage)?;
        let subject = email_copy(locale, kind, "subject");
        let intro = email_copy(locale, kind, "intro");
        let label = email_copy(locale, kind, "label");
        let expiry = email_copy(locale, kind, "expiry");
        let warning = email_copy(locale, kind, "warning");
        let detail_copy = email_copy(locale, kind, "detail");
        let detail = format!("<p>{}</p>", html_escape(&detail_copy));
        let html = html_email(locale, kind, &detail);
        let text = format!("{intro}\n\n{label}\n{detail_copy}\n\n{expiry}\n\n{warning}\n");
        let message = alternative(&self.sender, recipient, &subject, text, html)?;
        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }

    pub async fn send_verification(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        let recipient = recipient
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidMessage)?;
        if token.len() != 6 || !token.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(MailerError::InvalidMessage);
        }
        let message = Message::builder()
            .from(self.sender.clone())
            .to(recipient)
            .subject("Your Amethys verification code")
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .body(format!(
                "Welcome to Amethys.\n\nEnter this six-digit code in the Amethys Launcher to verify your email address:\n\n{}\n\nThe code expires in 30 minutes and can only be used once. If you did not request this account, you can ignore this message.\n",
                token.as_str()
            ))
            .map_err(|_| MailerError::InvalidMessage)?;

        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl AccountMailDelivery for AccountMailer {
    async fn send_verification(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        AccountMailer::send_verification(self, recipient, locale, token).await
    }

    async fn send_password_reset(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        AccountMailer::send_password_reset(self, recipient, locale, token).await
    }

    async fn send_email_change(
        &self,
        recipient: &str,
        locale: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        AccountMailer::send_email_change(self, recipient, locale, token).await
    }

    async fn send_notification(
        &self,
        recipient: &str,
        locale: &str,
        kind: &str,
    ) -> Result<(), MailerError> {
        AccountMailer::send_notification(self, recipient, locale, kind).await
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountMailer, MailerError, email_copy};
    use uuid::Uuid;

    #[test]
    fn accepts_secure_smtp_and_public_urls() {
        let smtp_password = format!("Amethys SMTP test {}", Uuid::new_v4());
        assert!(
            AccountMailer::from_values(
                "smtp.example.test",
                587,
                "mailer",
                &smtp_password,
                "Amethys <no-reply@example.test>",
                "https://accounts.example.test",
            )
            .is_ok()
        );
        assert!(
            AccountMailer::from_values(
                "smtp.example.test",
                465,
                "mailer",
                &smtp_password,
                "no-reply@example.test",
                "https://accounts.example.test",
            )
            .is_ok()
        );
        assert!(
            AccountMailer::from_values(
                "localhost",
                2525,
                "mailer",
                &smtp_password,
                "no-reply@example.test",
                "http://localhost:3000",
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_insecure_or_ambiguous_mailer_configuration() {
        let smtp_password = format!("Amethys SMTP test {}", Uuid::new_v4());
        for public_url in [
            "http://accounts.example.test",
            "http://localhost.attacker.test",
            "https://user:password@accounts.example.test",
            "https://accounts.example.test/?token=leak",
            "https://accounts.example.test/#fragment",
        ] {
            assert!(matches!(
                AccountMailer::from_values(
                    "smtp.example.test",
                    587,
                    "mailer",
                    &smtp_password,
                    "no-reply@example.test",
                    public_url,
                ),
                Err(MailerError::InvalidConfiguration)
            ));
        }

        assert!(
            AccountMailer::from_values(
                "smtp.example.test\r\nMAIL FROM:<attacker@example.test>",
                587,
                "mailer",
                &smtp_password,
                "no-reply@example.test",
                "https://accounts.example.test",
            )
            .is_err()
        );
    }

    #[test]
    fn notification_catalog_resolves_all_supported_locales() {
        for locale in [
            "fr-FR", "fr-BE", "fr-CH", "fr-CA", "en-US", "en-GB", "en-CA", "es-ES", "es-MX",
            "de-DE", "de-CH", "it-IT", "pt-BR",
        ] {
            for kind in ["device", "security", "notice"] {
                assert_ne!(email_copy(locale, kind, "subject"), "Amethys Launcher");
                assert_ne!(email_copy(locale, kind, "warning"), "Amethys Launcher");
                assert_ne!(email_copy(locale, kind, "detail"), "Amethys Launcher");
            }
        }
    }

    #[test]
    fn email_catalog_resolves_all_supported_regional_locales() {
        for locale in [
            "fr-FR", "fr-BE", "fr-CH", "fr-CA", "en-US", "en-GB", "en-CA", "es-ES", "es-MX",
            "de-DE", "de-CH", "it-IT", "pt-BR",
        ] {
            assert_ne!(email_copy(locale, "verify", "subject"), "Amethys Launcher");
        }
        assert_eq!(
            email_copy("en-GB", "verify", "subject"),
            "Your Amethys Launcher verification code"
        );
    }
}
