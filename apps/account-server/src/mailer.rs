//! SMTP delivery for account ownership verification.
//!
//! The transport requires STARTTLS and never logs message bodies or tokens.

use std::{sync::Arc, time::Duration};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::Mailbox,
    transport::smtp::{authentication::Credentials, client::Tls},
};
use thiserror::Error;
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
        if host.is_empty()
            || !host.is_ascii()
            || host
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
            || username.is_empty()
            || password.is_empty()
            || public_base_url.len() > 2048
            || !(public_base_url.starts_with("https://")
                || public_base_url.starts_with("http://localhost")
                || public_base_url.starts_with("http://127.0.0.1"))
            || public_base_url.bytes().any(|byte| byte.is_ascii_control())
        {
            return Err(MailerError::InvalidConfiguration);
        }

        let sender = sender
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidConfiguration)?;
        let credentials = Credentials::new(username.to_owned(), password.to_owned());
        let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(port)
            .tls(Tls::Required(
                lettre::transport::smtp::client::TlsParameters::new(host.to_owned())
                    .map_err(|_| MailerError::InvalidConfiguration)?,
            ))
            .credentials(credentials)
            .timeout(Some(Duration::from_secs(10)))
            .build();

        Ok(Arc::new(Self {
            transport,
            sender,
            public_base_url: public_base_url.trim_end_matches('/').to_owned(),
        }))
    }

    pub async fn send_verification(
        &self,
        recipient: &str,
        token: &Zeroizing<String>,
    ) -> Result<(), MailerError> {
        let recipient = recipient
            .parse::<Mailbox>()
            .map_err(|_| MailerError::InvalidMessage)?;
        let url = format!(
            "{}/verify-email#token={}",
            self.public_base_url,
            token.as_str()
        );
        let message = Message::builder()
            .from(self.sender.clone())
            .to(recipient)
            .subject("Verify your Amethys account")
            .header(lettre::message::header::ContentType::TEXT_PLAIN)
            .body(format!(
                "Welcome to Amethys.\n\nOpen this link to verify your email address:\n{url}\n\nThis link expires in 30 minutes and can only be used once.\n\nIf you did not request this account, you can ignore this message.\n"
            ))
            .map_err(|_| MailerError::InvalidMessage)?;

        self.transport
            .send(message)
            .await
            .map_err(|_| MailerError::Delivery)?;
        Ok(())
    }
}
