//! Security notices: an email to a person when their sign-in changes, so a
//! change they did not make does not go unnoticed. Sent only when the
//! instance can send email (`mail::Smtp::resolve`), in the background: a
//! failure is logged and never fails the request that caused it.

use chrono::{DateTime, Utc};
use lettre::Message;
use lettre::message::header::ContentType;

use crate::config::{DEFAULT_FROM, SmtpSettings};
use crate::db::DbPool;
use crate::services::mail;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SecurityNotice {
    TwoFactorOn,
    TwoFactorOff,
    /// An admin turned it off.
    TwoFactorReset,
    RecoveryCodesRegenerated,
    /// The right password, then too many wrong codes.
    TooManyCodes,
}

impl SecurityNotice {
    fn subject(self) -> &'static str {
        match self {
            Self::TwoFactorOn => "Two-factor sign-in turned on",
            Self::TwoFactorOff | Self::TwoFactorReset => "Two-factor sign-in turned off",
            Self::RecoveryCodesRegenerated => "New recovery codes",
            Self::TooManyCodes => "Too many wrong two-factor codes",
        }
    }

    fn body(self, at: &str) -> String {
        match self {
            Self::TwoFactorOn => format!(
                "Two-factor sign-in was turned on for your Rustrak account at {at}, \
and every other session was signed out.\n\n\
If you did not do this, someone else knows your password: ask an admin to \
reset your two-factor sign-in, then change your password."
            ),
            Self::TwoFactorOff => format!(
                "Two-factor sign-in was turned off for your Rustrak account at {at}. \
Your password alone now signs you in.\n\n\
If you did not do this, change your password and turn it on again."
            ),
            Self::TwoFactorReset => format!(
                "An admin turned off two-factor sign-in for your Rustrak account at {at}, \
and your sessions were ended. Your password alone signs you in until you turn \
it on again.\n\n\
If you did not ask for this, tell your admin."
            ),
            Self::RecoveryCodesRegenerated => format!(
                "New recovery codes were made for your Rustrak account at {at}. \
The old ones no longer work.\n\n\
If you did not do this, change your password."
            ),
            Self::TooManyCodes => format!(
                "Someone got past the first step of signing in to your Rustrak account \
(your password or your SSO provider) and then entered too many wrong \
two-factor codes, at {at}. Codes are refused for the next 15 minutes.\n\n\
If this was not you, change your password, or tell your admin if you sign \
in with SSO."
            ),
        }
    }
}

/// The notice from `from` to `to`, as of `at`.
pub fn message(
    from: &str,
    to: &str,
    notice: SecurityNotice,
    at: DateTime<Utc>,
) -> Result<Message, String> {
    let from = from
        .parse()
        .unwrap_or_else(|_| DEFAULT_FROM.parse().expect("valid fallback address"));
    let to = to.parse().map_err(|e| format!("Invalid recipient: {e}"))?;
    let at = at.format("%Y-%m-%d %H:%M UTC").to_string();
    Message::builder()
        .from(from)
        .to(to)
        .subject(notice.subject())
        .header(ContentType::TEXT_PLAIN)
        .body(format!(
            "{}\n\n--\nAn automatic security notice from Rustrak.\n",
            notice.body(&at)
        ))
        .map_err(|e| e.to_string())
}

/// Sends `notice` to `to` in the background, if the instance sends email.
pub fn notify(pool: &DbPool, env: &SmtpSettings, to: &str, notice: SecurityNotice) {
    let (pool, env, to) = (pool.clone(), env.clone(), to.to_string());
    tokio::spawn(async move {
        let sent = async {
            let Some(smtp) = mail::Smtp::resolve(&pool, &env)
                .await
                .map_err(|e| e.to_string())?
            else {
                return Ok(());
            };
            let message = message(&smtp.settings.from_address, &to, notice, Utc::now())?;
            smtp.send(message).await
        };
        if let Err(e) = sent.await {
            log::warn!("Security notice {notice:?} not sent: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(notice: SecurityNotice) -> String {
        let at = DateTime::parse_from_rfc3339("2026-12-03T10:15:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let message = message("rustrak@example.com", "ana@example.com", notice, at).unwrap();
        String::from_utf8(message.formatted()).unwrap()
    }

    #[test]
    fn a_notice_goes_to_the_person_with_when_it_happened() {
        let wire = wire(SecurityNotice::TwoFactorOff);
        assert!(wire.contains("To: ana@example.com"));
        assert!(wire.contains("From: rustrak@example.com"));
        assert!(wire.contains("Subject: Two-factor sign-in turned off"));
        // The body is wrapped on the wire; its text is checked unwrapped.
        assert!(
            SecurityNotice::TwoFactorOff
                .body("2026-12-03 10:15 UTC")
                .contains("at 2026-12-03 10:15 UTC")
        );
    }

    #[test]
    fn each_notice_says_what_changed() {
        for (notice, says) in [
            (SecurityNotice::TwoFactorOn, "was turned on"),
            (SecurityNotice::TwoFactorOff, "was turned off"),
            (SecurityNotice::TwoFactorReset, "An admin turned off"),
            (
                SecurityNotice::RecoveryCodesRegenerated,
                "New recovery codes",
            ),
            (SecurityNotice::TooManyCodes, "too many wrong"),
        ] {
            assert!(notice.body("now").contains(says), "{notice:?}");
        }
    }

    #[test]
    fn a_bad_sender_falls_back_and_a_bad_recipient_is_refused() {
        let now = Utc::now();
        assert!(
            message(
                "not an address",
                "ana@example.com",
                SecurityNotice::TwoFactorOn,
                now
            )
            .is_ok()
        );
        assert!(
            message(
                "rustrak@example.com",
                "nope",
                SecurityNotice::TwoFactorOn,
                now
            )
            .is_err()
        );
    }
}
