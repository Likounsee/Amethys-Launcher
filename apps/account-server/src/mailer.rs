//! SMTP delivery for account ownership verification.
//!
//! The transport requires TLS (implicit TLS on port 465, STARTTLS otherwise)
//! and never logs message bodies or tokens.

use std::{sync::Arc, time::Duration};

use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor, message::{Mailbox, MultiPart, SinglePart},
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


fn html_escape(v: &str) -> String {
    v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\\'', "&#39;")
}
fn html_email(title: &str, lead: &str, detail: &str) -> String {
    format!("<!doctype html><html lang=\\"fr\\"><head><meta charset=\\"utf-8\\"><meta name=\\"viewport\\" content=\\"width=device-width,initial-scale=1\\"></head><body style=\\"margin:0;padding:32px 12px;background:#0D0A11;color:#f5eff8;font-family:Arial,Helvetica,sans-serif\\"><table role=\\"presentation\\" width=\\"100%\\"><tr><td align=\\"center\\"><table role=\\"presentation\\" width=\\"100%\\" style=\\"max-width:560px;background:#191420;border:1px solid #34283d;border-radius:16px\\"><tr><td style=\\"padding:30px 32px\\"><div style=\\"font-size:13px;font-weight:bold;letter-spacing:2px;color:#E45BD4\\">◆ AMETHYS LAUNCHER</div><h1 style=\\"font-size:25px;color:#fff\\">{}</h1><p style=\\"color:#d4cbdc;line-height:1.65\\">{}</p><div style=\\"padding:20px;background:#211829;border:1px solid #493453;border-radius:12px;color:#fff;line-height:1.7\\">{}</div><p style=\\"margin-top:22px;color:#9e91a8;font-size:12px\\">Si vous n’êtes pas à l’origine de cette demande, ignorez cet e-mail.</p></td></tr></table></td></tr></table></body></html>",html_escape(title),html_escape(lead),detail)
}
fn alternative(sender: &Mailbox, recipient: Mailbox, subject: &str, text: String, html: String) -> Result<Message, MailerError> {
    Message::builder().from(sender.clone()).to(recipient).subject(subject)
        .multipart(MultiPart::alternative().singlepart(SinglePart::plain(text)).singlepart(SinglePart::html(html)))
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

    pub async fn send_password_reset(&self, recipient: &str, token: &Zeroizing<String>) -> Result<(), MailerError> {
        let recipient = recipient.parse::<Mailbox>().map_err(|_| MailerError::InvalidMessage)?;
        let url = format!("{}/reset-password.html#token={}", self.public_base_url, token.as_str());
        let text = format!("Une réinitialisation du mot de passe de votre compte Amethys Launcher a été demandée.\\n\\nLien sécurisé :\\n{url}\\n\\nCe lien expire dans 30 minutes et ne peut être utilisé qu’une seule fois.\\n");
        let detail = format!("<p>Utilisez ce lien sécurisé pour choisir un nouveau mot de passe.</p><p><a href=\\"{}\\" style=\\"display:inline-block;padding:12px 18px;border-radius:8px;background:#E45BD4;color:#160f1c;text-decoration:none;font-weight:bold\\">Réinitialiser le mot de passe</a></p><p>Expiration : 30 minutes.</p>",html_escape(&url));
        let html = html_email("Réinitialiser votre mot de passe", "Une demande de réinitialisation a été effectuée pour votre compte.", &detail);
        let message = alternative(&self.sender, recipient, "Réinitialiser votre mot de passe Amethys Launcher", text, html)?;
        self.transport.send(message).await.map_err(|_| MailerError::Delivery)?; Ok(())
    }

    pub async fn send_email_change(&self, recipient: &str, token: &Zeroizing<String>) -> Result<(), MailerError> {
        let recipient = recipient.parse::<Mailbox>().map_err(|_| MailerError::InvalidMessage)?;
        let text = format!("Une modification de l’adresse e-mail de votre compte Amethys Launcher a été demandée.\\n\\nSaisissez ce code dans les paramètres du compte :\\n{}\\n\\nLe code expire dans 30 minutes.\\n",token.as_str());
        let detail = format!("<div style=\\"text-align:center;font-size:32px;font-weight:bold;letter-spacing:9px;color:#E45BD4\\">{}</div><p style=\\"text-align:center\\">Ce code expire dans 30 minutes.</p>",html_escape(token.as_str()));
        let html = html_email("Confirmer votre adresse e-mail", "Saisissez ce code dans les paramètres de votre compte Amethys Launcher.", &detail);
        let message = alternative(&self.sender, recipient, "Confirmer votre adresse e-mail Amethys Launcher", text, html)?;
        self.transport.send(message).await.map_err(|_| MailerError::Delivery)?; Ok(())
    }

    pub async fn send_verification(&self, recipient: &str, token: &Zeroizing<String>) -> Result<(), MailerError> {
        let recipient = recipient.parse::<Mailbox>().map_err(|_| MailerError::InvalidMessage)?;
        let text = format!("Bienvenue sur Amethys Launcher.\\n\\nSaisissez ce code à six chiffres dans le Launcher :\\n\\n{}\\n\\nLe code expire dans 5 minutes et ne peut être utilisé qu’une seule fois. Ne le partagez avec personne.\\n",token.as_str());
        let detail = format!("<div style=\\"text-align:center;font-size:36px;font-weight:bold;letter-spacing:10px;color:#E45BD4\\">{}</div><p style=\\"text-align:center\\">Valable pendant 5 minutes. Ne partagez jamais ce code.</p>",html_escape(token.as_str()));
        let html = html_email("Vérifiez votre adresse e-mail", "Bienvenue sur Amethys Launcher. Voici votre code de vérification :", &detail);
        let message = alternative(&self.sender, recipient, "Votre code de vérification Amethys Launcher", text, html)?;
        self.transport.send(message).await.map_err(|_| MailerError::Delivery)?; Ok(())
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
