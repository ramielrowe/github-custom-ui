use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use rsa::{
    PrivateKey,
    pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey, LineEnding},
    traits::PublicKeyParts,
};
use serde_json::{Value, json};

#[derive(Clone)]
pub struct KeyPair {
    /// In the PKCS#1 form that GitHub gives out.
    pub private_pem: String,
    public_pem: String,
    modulus: String,
    exponent: String,
}

impl KeyPair {
    pub fn generate() -> Self {
        let key = PrivateKey::new(&mut rand::rng(), 2048).expect("key generation");
        let public = key.to_public_key();
        Self {
            private_pem: key.to_pkcs1_pem(LineEnding::LF).expect("a valid key").to_string(),
            public_pem: public.to_pkcs1_pem(LineEnding::LF).expect("a valid key"),
            modulus: URL_SAFE_NO_PAD.encode(public.n_bytes()),
            exponent: URL_SAFE_NO_PAD.encode(public.e_bytes()),
        }
    }

    pub fn sign(&self, key_id: &str, claims: &Value) -> String {
        let header = Header { kid: Some(key_id.to_owned()), ..Header::new(Algorithm::RS256) };
        let key = EncodingKey::from_rsa_pem(self.private_pem.as_bytes()).expect("a valid key");
        jsonwebtoken::encode(&header, claims, &key).expect("signing")
    }

    /// The claims of a token that this key signed. The caller checks the times.
    pub fn verify(&self, token: &str) -> Option<Value> {
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_exp = false;
        validation.validate_aud = false;
        validation.required_spec_claims.clear();
        let key = DecodingKey::from_rsa_pem(self.public_pem.as_bytes()).expect("a valid key");
        jsonwebtoken::decode(token, &key, &validation).ok().map(|data| data.claims)
    }

    pub fn jwk(&self, key_id: &str) -> Value {
        json!({ "kty": "RSA", "alg": "RS256", "use": "sig", "kid": key_id, "n": self.modulus, "e": self.exponent })
    }
}
