//! SMTP delivery for account ownership verification.
//!
//! The transport requires TLS (implicit TLS on port 465, STARTTLS otherwise)
//! and never logs message bodies or tokens.

use std::{sync::Arc, time::Duration};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::Mailbox,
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
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError>;

    async fn send_password_reset(
        &self,
        recipient: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError>;

    async fn send_email_change(
        &self,
        recipient: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError>;
}

#[derive(Clone)]
pub struct AccountMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    sender: Mailbox,
    public_base_url: String,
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
        let message = Message::builder()
            .from(self.sender.clone())
            .to(recipient)
            .subject("Reset your Amethys password")
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .body(format!(
                "A password reset was requested for your Amethys account.\n\nOpen this link to choose a new password:\n{url}\n\nThis link expires in 30 minutes and can only be used once. All active sessions will be revoked after a successful reset. If you did not request this, you can ignore this message.\n"
            ))
            .map_err(|_| MailerError::InvalidMessage)?;

        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }

    pub async fn send_email_change(
        &self,
        recipient: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        let recipient = recipient
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidMessage)?;
        let message = Message::builder()
            .from(self.sender.clone())
            .to(recipient)
            .subject("Confirm your Amethys email change")
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .body(format!(
                "A change to your Amethys account email was requested.\n\nEnter this one-time code in the Amethys Launcher account settings:\n{}\n\nThe code expires in 30 minutes. If you did not request this change, ignore this message.\n",
                token.as_str()
            ))
            .map_err(|_| MailerError::InvalidMessage)?;
        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }

    pub async fn send_verification(
        &self,
        recipient: &str,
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
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        AccountMailer::send_verification(self, recipient, token).await
    }

    async fn send_password_reset(
        &self,
        recipient: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        AccountMailer::send_password_reset(self, recipient, token).await
    }

    async fn send_email_change(
        &self,
        recipient: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        AccountMailer::send_email_change(self, recipient, token).await
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountMailer, MailerError};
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
}
