//! Invitation string and secret proof (spec §6.2, §3.3).
//!
//! Format: `dnjroom1:<EndpointTicket>#<32-byte secret, base32 no padding>`.
//! The ticket carries the host's `EndpointId` and its relay/direct addresses;
//! the secret never leaves the invite except as an HMAC proof.
//!
//! NEVER log an `Invite`, its string form or the secret. `Debug` is redacted
//! on purpose, and every error here names the problem, never the input.

use data_encoding::{BASE32_NOPAD, HEXLOWER_PERMISSIVE};
use hmac::{Hmac, Mac};
use iroh::{EndpointAddr, EndpointId};
use iroh_tickets::endpoint::EndpointTicket;
use rand::RngCore;
use sha2::Sha256;

pub const INVITE_PREFIX: &str = "dnjroom1:";
pub const SECRET_LEN: usize = 32;
const PROOF_DOMAIN: &[u8] = b"dnj-room-v1";
/// Generous bound on a pasted invite (a ticket with a handful of addresses is
/// a few hundred chars).
const MAX_INVITE_LEN: usize = 4096;

#[derive(Clone)]
pub struct Secret([u8; SECRET_LEN]);

impl Secret {
    pub fn random() -> Self {
        let mut b = [0u8; SECRET_LEN];
        rand::rngs::OsRng.fill_bytes(&mut b);
        Secret(b)
    }

    #[cfg(test)]
    pub fn from_bytes(b: [u8; SECRET_LEN]) -> Self {
        Secret(b)
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

#[derive(Clone)]
pub struct Invite {
    pub addr: EndpointAddr,
    pub secret: Secret,
}

impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invite(<redacted>)")
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum InviteError {
    Prefix,
    Shape,
    Ticket,
    Secret,
    TooLong,
}

impl std::fmt::Display for InviteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            InviteError::Prefix => "not a dnjplayer room invite",
            InviteError::Shape => "the invite is incomplete",
            InviteError::Ticket => "the invite's address part is invalid",
            InviteError::Secret => "the invite's secret part is invalid",
            InviteError::TooLong => "the invite is too long",
        })
    }
}

impl Invite {
    pub fn encode(&self) -> String {
        let ticket = EndpointTicket::new(self.addr.clone());
        format!(
            "{INVITE_PREFIX}{ticket}#{}",
            BASE32_NOPAD.encode(&self.secret.0).to_ascii_lowercase()
        )
    }

    /// Lenient about surrounding whitespace and the secret's case (people
    /// paste from chats); strict about everything else.
    pub fn decode(s: &str) -> Result<Invite, InviteError> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        if s.len() > MAX_INVITE_LEN {
            return Err(InviteError::TooLong);
        }
        let rest = s
            .get(..INVITE_PREFIX.len())
            .filter(|p| p.eq_ignore_ascii_case(INVITE_PREFIX))
            .and_then(|_| s.get(INVITE_PREFIX.len()..))
            .ok_or(InviteError::Prefix)?;
        let (ticket, secret) = rest.rsplit_once('#').ok_or(InviteError::Shape)?;
        if ticket.is_empty() || secret.is_empty() {
            return Err(InviteError::Shape);
        }
        let ticket: EndpointTicket = ticket.parse().map_err(|_| InviteError::Ticket)?;
        let bytes = BASE32_NOPAD
            .decode(secret.to_ascii_uppercase().as_bytes())
            .map_err(|_| InviteError::Secret)?;
        let secret: [u8; SECRET_LEN] = bytes.try_into().map_err(|_| InviteError::Secret)?;
        Ok(Invite {
            addr: ticket.endpoint_addr().clone(),
            secret: Secret(secret),
        })
    }
}

fn mac(secret: &Secret, host: &EndpointId, guest: &EndpointId) -> Hmac<Sha256> {
    // HMAC accepts keys of any length; this cannot fail.
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&secret.0)
        .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
    m.update(PROOF_DOMAIN);
    m.update(host.as_bytes());
    m.update(guest.as_bytes());
    m
}

/// `hex(HMAC-SHA256(secret, "dnj-room-v1" ‖ host_id ‖ guest_id))`.
pub fn proof(secret: &Secret, host: &EndpointId, guest: &EndpointId) -> String {
    HEXLOWER_PERMISSIVE.encode(&mac(secret, host, guest).finalize().into_bytes())
}

/// Constant-time check (`Mac::verify_slice` compares with `subtle`). Bound to
/// the authenticated guest id from the QUIC handshake, so a proof cannot be
/// replayed by another endpoint.
pub fn verify_proof(secret: &Secret, host: &EndpointId, guest: &EndpointId, proof_hex: &str) -> bool {
    let Ok(given) = HEXLOWER_PERMISSIVE.decode(proof_hex.as_bytes()) else {
        return false;
    };
    mac(secret, host, guest).verify_slice(&given).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    fn id() -> EndpointId {
        SecretKey::generate().public()
    }

    fn sample_invite() -> Invite {
        let addr = EndpointAddr::new(id()).with_ip_addr("127.0.0.1:4242".parse().unwrap());
        Invite { addr, secret: Secret::from_bytes([7u8; 32]) }
    }

    #[test]
    fn round_trip() {
        let inv = sample_invite();
        let s = inv.encode();
        assert!(s.starts_with(INVITE_PREFIX));
        let back = Invite::decode(&s).unwrap();
        assert_eq!(back.addr, inv.addr);
        assert_eq!(back.secret.0, inv.secret.0);
        // Pasted with whitespace / line breaks and an upper-cased secret.
        let (head, sec) = s.rsplit_once('#').unwrap();
        let messy = format!("  {head}\n#{} \n", sec.to_ascii_uppercase());
        assert_eq!(Invite::decode(&messy).unwrap().secret.0, inv.secret.0);
    }

    #[test]
    fn random_secrets_differ() {
        assert_ne!(Secret::random().0, Secret::random().0);
    }

    #[test]
    fn garbage_is_rejected() {
        let good = sample_invite().encode();
        let (head, sec) = good.rsplit_once('#').unwrap();
        let ticket = head.strip_prefix(INVITE_PREFIX).unwrap();
        assert_eq!(Invite::decode("").unwrap_err(), InviteError::Prefix);
        assert_eq!(Invite::decode("hello world").unwrap_err(), InviteError::Prefix);
        assert_eq!(Invite::decode(&format!("dnj1:{ticket}#{sec}")).unwrap_err(), InviteError::Prefix);
        assert_eq!(Invite::decode(&format!("{INVITE_PREFIX}{ticket}")).unwrap_err(), InviteError::Shape);
        assert_eq!(Invite::decode(&format!("{INVITE_PREFIX}#{sec}")).unwrap_err(), InviteError::Shape);
        assert_eq!(Invite::decode(&format!("{INVITE_PREFIX}{ticket}#")).unwrap_err(), InviteError::Shape);
        assert_eq!(
            Invite::decode(&format!("{INVITE_PREFIX}endpointgarbage#{sec}")).unwrap_err(),
            InviteError::Ticket
        );
        assert_eq!(
            Invite::decode(&format!("{INVITE_PREFIX}{ticket}#{}", &sec[..sec.len() - 4])).unwrap_err(),
            InviteError::Secret,
            "short secret"
        );
        assert_eq!(
            Invite::decode(&format!("{INVITE_PREFIX}{ticket}#!!!!")).unwrap_err(),
            InviteError::Secret
        );
        assert_eq!(Invite::decode(&"x".repeat(5000)).unwrap_err(), InviteError::TooLong);
        // Multi-byte input at the prefix boundary must not panic.
        assert_eq!(Invite::decode("dnjroomñ:abc#def").unwrap_err(), InviteError::Prefix);
    }

    #[test]
    fn debug_never_prints_the_secret() {
        let inv = sample_invite();
        let dbg = format!("{inv:?} {:?}", inv.secret);
        assert!(!dbg.contains(&BASE32_NOPAD.encode(&inv.secret.0).to_ascii_lowercase()));
        assert!(dbg.contains("redacted"));
    }

    #[test]
    fn hmac_accepts_the_right_proof() {
        let (h, g) = (id(), id());
        let s = Secret::random();
        let p = proof(&s, &h, &g);
        assert_eq!(p.len(), 64);
        assert!(verify_proof(&s, &h, &g, &p));
        assert!(verify_proof(&s, &h, &g, &p.to_ascii_uppercase()), "hex case is irrelevant");
    }

    #[test]
    fn hmac_rejects_wrong_secret_ids_and_garbage() {
        let (h, g, other) = (id(), id(), id());
        let s = Secret::random();
        let p = proof(&s, &h, &g);
        assert!(!verify_proof(&Secret::random(), &h, &g, &p), "wrong secret");
        assert!(!verify_proof(&s, &h, &other, &p), "replayed by another guest");
        assert!(!verify_proof(&s, &other, &g, &p), "for another host");
        assert!(!verify_proof(&s, &g, &h, &p), "ids swapped");
        assert!(!verify_proof(&s, &h, &g, &p[..62]), "truncated");
        assert!(!verify_proof(&s, &h, &g, "zz"), "not hex");
        assert!(!verify_proof(&s, &h, &g, ""), "empty");
    }
}
