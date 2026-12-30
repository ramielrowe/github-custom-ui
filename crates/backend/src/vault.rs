use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use std::sync::Arc;

const NONCE_LENGTH: usize = 24;

/// Encrypts what must not be readable in the database or in a browser.
#[derive(Clone)]
pub struct Vault(Arc<XChaCha20Poly1305>);

impl Vault {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(Arc::new(XChaCha20Poly1305::new(key.into())))
    }

    /// The result opens only for the same `place`, so it cannot be moved to another one.
    pub fn seal(&self, place: &str, secret: &str) -> Vec<u8> {
        let nonce: [u8; NONCE_LENGTH] = rand::random();
        let payload = Payload { msg: secret.as_bytes(), aad: place.as_bytes() };
        let sealed = self.0.encrypt(&XNonce::from(nonce), payload).expect("the text is short");
        [nonce.as_slice(), &sealed].concat()
    }

    /// Gives nothing if it was sealed with another key or for another place, or was changed.
    pub fn open(&self, place: &str, sealed: &[u8]) -> Option<String> {
        let (nonce, sealed) = sealed.split_first_chunk::<NONCE_LENGTH>()?;
        let payload = Payload { msg: sealed, aad: place.as_bytes() };
        String::from_utf8(self.0.decrypt(&XNonce::from(*nonce), payload).ok()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_with_the_same_key_and_place() {
        let vault = Vault::new(&[1; 32]);
        let sealed = vault.seal("a", "secret");
        assert_eq!(vault.open("a", &sealed).as_deref(), Some("secret"));
        assert_ne!(sealed, vault.seal("a", "secret"));
        assert!(!sealed.windows(6).any(|part| part == b"secret"));

        assert_eq!(vault.open("b", &sealed), None);
        assert_eq!(Vault::new(&[2; 32]).open("a", &sealed), None);
        let mut changed = sealed.clone();
        changed[30] ^= 1;
        assert_eq!(vault.open("a", &changed), None);
        assert_eq!(vault.open("a", &sealed[..10]), None);
    }
}
