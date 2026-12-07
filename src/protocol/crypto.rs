//! Online-mode login: the server key, the AES/CFB8 stream cipher and Mojang session verification.

use aes::cipher::{BlockCipherEncrypt, KeyInit};
use aes::Aes128;
use anyhow::{bail, Context, Result};
use rsa::pkcs8::EncodePublicKey;
use rsa::PrivateKey;
use sha1::{Digest, Sha1};

/// The RSA key pair announced in the encryption request.
pub struct ServerKey {
    private: PrivateKey,
    pub public_der: Vec<u8>,
}

impl ServerKey {
    pub fn generate() -> Result<Self> {
        let private = PrivateKey::new(&mut rand::rng(), 1024).context("generating the server key")?;
        let public_der = private.to_public_key().to_public_key_der().context("encoding the server key")?.into_vec();
        Ok(ServerKey { private, public_der })
    }
    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
        self.private.pkcs1v15_decrypt(data).context("decrypting the client's key")
    }
}

/// AES-128 in CFB8 mode, the protocol's stream cipher (key = IV = shared secret).
pub struct Cfb8 {
    aes: Aes128,
    shift: [u8; 16],
}

impl Cfb8 {
    pub fn new(secret: &[u8]) -> Result<Self> {
        let shift: [u8; 16] = secret.try_into().context("the shared secret must be 16 bytes")?;
        Ok(Cfb8 { aes: Aes128::new(&shift.into()), shift })
    }
    fn keystream_byte(&self) -> u8 {
        let mut block = self.shift.into();
        self.aes.encrypt_block(&mut block);
        block[0]
    }
    fn push(&mut self, ciphertext: u8) {
        self.shift.copy_within(1.., 0);
        self.shift[15] = ciphertext;
    }
    pub fn encrypt(&mut self, buf: &mut [u8]) {
        for b in buf {
            *b ^= self.keystream_byte();
            self.push(*b);
        }
    }
    pub fn decrypt(&mut self, buf: &mut [u8]) {
        for b in buf {
            let c = *b;
            *b ^= self.keystream_byte();
            self.push(c);
        }
    }
}

/// Minecraft's "server hash": a SHA-1 printed as a signed two's-complement hex number.
pub fn server_hash(server_id: &str, secret: &[u8], public_der: &[u8]) -> String {
    let mut digest: [u8; 20] = Sha1::new().chain_update(server_id).chain_update(secret).chain_update(public_der).finalize().into();
    let negative = digest[0] & 0x80 != 0;
    if negative {
        // two's complement
        let mut carry = true;
        for b in digest.iter_mut().rev() {
            *b = !*b;
            if carry {
                (*b, carry) = b.overflowing_add(1);
            }
        }
    }
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let trimmed = hex.trim_start_matches('0');
    format!("{}{}", if negative { "-" } else { "" }, if trimmed.is_empty() { "0" } else { trimmed })
}

/// A verified Mojang profile.
#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub id: u128,
    pub name: String,
    pub properties: Vec<Property>,
}

#[derive(Clone, Debug)]
pub struct Property {
    pub name: String,
    pub value: String,
    pub signature: Option<String>,
}

/// Ask the session server whether `name` really joined with this server hash.
pub async fn has_joined(session_server: &str, name: &str, hash: &str, permit: tokio::sync::OwnedSemaphorePermit) -> Result<Profile> {
    let url = format!("{}/session/minecraft/hasJoined", session_server.trim_end_matches('/'));
    let (name, hash) = (name.to_string(), hash.to_string());
    let (status, v) = tokio::task::spawn_blocking(move || -> Result<(u16, serde_json::Value)> {
        let _permit = permit; // The blocking request can outlive the login timeout.
                              // ureq is built without a TLS provider of its own; rustls uses the one installed here.
                              // rustls marks ring deprecated for lacking post-quantum key exchange, which this one
                              // request to the session server can do without.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut resp = ureq::get(&url)
            .query("username", &name)
            .query("serverId", &hash)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(8)))
            // "no such login" is a 204 or a 4xx; all of them are reported the same way below
            .http_status_as_error(false)
            .build()
            .call()
            .map_err(Box::new)?;
        let status = resp.status().as_u16();
        Ok((status, if status == 200 { resp.body_mut().read_json()? } else { serde_json::Value::Null }))
    })
    .await??;
    if status != 200 {
        bail!("the session server didn't recognise this login (status {status})");
    }
    let id = v["id"].as_str().and_then(super::codec::parse_uuid).context("session server sent no id")?;
    let properties = v["properties"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(Property {
                name: p["name"].as_str()?.to_string(),
                value: p["value"].as_str()?.to_string(),
                signature: p["signature"].as_str().map(str::to_string),
            })
        })
        .collect();
    Ok(Profile { id, name: v["name"].as_str().unwrap_or_default().to_string(), properties })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_key_decrypts_what_a_client_encrypts_to_it() {
        use rsa::pkcs8::DecodePublicKey;
        let key = ServerKey::generate().unwrap();
        // A client only ever sees the DER bytes from the encryption request.
        let public = rsa::PublicKey::from_public_key_der(&key.public_der).unwrap();
        let secret = [7u8; 16];
        let sealed = public.pkcs1v15_encrypt(&secret).unwrap();
        assert_eq!(sealed.len(), 128, "the protocol's key is 1024 bits");
        assert_eq!(key.decrypt(&sealed).unwrap(), secret);
        // Bad padding is answered with a made-up message, not an error, so nothing leaks through
        // timing. The login catches it at the challenge and at the secret's length.
        assert_ne!(key.decrypt(&[1u8; 128]).unwrap_or_default(), secret);
    }

    #[tokio::test]
    #[ignore = "talks to Mojang's session server"]
    async fn the_session_server_answers_over_tls() {
        let permit = std::sync::Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned().unwrap();
        let e = has_joined("https://sessionserver.mojang.com", "nobody", "0", permit).await.unwrap_err();
        assert!(e.to_string().contains("didn't recognise this login"), "{e:#}");
    }

    #[test]
    fn server_hashes() {
        // Independent signed SHA-1 vectors cover positive, negative and unpadded leading digits.
        let h = |s: &str| server_hash(s, &[], &[]);
        assert_eq!(h("fixture/0"), "-271bb05f1ca816430182a5eec22693dc08589b81");
        assert_eq!(h("fixture/2"), "190858af3752d9763502b7ebaf3346cf0e140bd6");
        assert_eq!(h("fixture/35"), "fdfe608b648f2e814a62ab7d6b3032f05bb1f9c");
    }

    #[test]
    fn cfb8_matches_nist() {
        // NIST SP 800-38A, CFB8-AES128.Encrypt; the protocol uses key = IV, so build the cipher by hand
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let mut c = Cfb8 { aes: Aes128::new(&key.into()), shift: iv };
        let mut data = hex("6bc1bee22e409f96e93d7e117393172aae2d");
        c.encrypt(&mut data);
        assert_eq!(data, hex("3b79424c9c0dd436bace9e0ed4586a4f32b9"));
        let mut d = Cfb8 { aes: Aes128::new(&key.into()), shift: iv };
        d.decrypt(&mut data);
        assert_eq!(data, hex("6bc1bee22e409f96e93d7e117393172aae2d"));
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
