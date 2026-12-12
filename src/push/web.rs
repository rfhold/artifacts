use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, Request, Url};
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Sender {
    key: EcdsaKeyPair,
    subject: String,
    client: Client,
}

fn crypto_error(_: ring::error::Unspecified) -> anyhow::Error {
    anyhow!("Web Push cryptographic operation failed")
}

impl Sender {
    pub fn load(path: &Path, subject: String) -> Result<Self> {
        let contact = Url::parse(&subject)?;
        ensure!(
            matches!(contact.scheme(), "mailto" | "https"),
            "Invalid VAPID_SUBJECT"
        );
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_FIXED_SIGNING;
        if !path.try_exists()? {
            let key = EcdsaKeyPair::generate_pkcs8(alg, &rng).map_err(crypto_error)?;
            let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            file.write_all(key.as_ref())?;
            file.as_file().sync_all()?;
            if let Err(err) = file.persist_noclobber(path)
                && err.error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(err.into());
            }
        }
        let key = EcdsaKeyPair::from_pkcs8(alg, &fs::read(path)?, &rng)
            .map_err(|_| anyhow!("Invalid VAPID signing key"))?;
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(std::time::Duration::from_secs(10))
            .build()?;
        Ok(Self {
            key,
            subject,
            client,
        })
    }

    pub fn public_key(&self) -> String {
        B64.encode(self.key.public_key())
    }

    pub fn request(&self, sub: &Subscription, payload: &[u8]) -> Result<Request> {
        let claims = json!({
            "aud": sub.endpoint.origin().ascii_serialization(),
            "exp": now_ms()? / 1000 + 3600,
            "sub": self.subject,
        });
        let unsigned = format!(
            "{}.{}",
            B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#),
            B64.encode(claims.to_string())
        );
        let sig = self
            .key
            .sign(&SystemRandom::new(), unsigned.as_bytes())
            .map_err(crypto_error)?;
        let authorization = format!(
            "vapid t={unsigned}.{}, k={}",
            B64.encode(sig),
            self.public_key()
        );
        Ok(self
            .client
            .post(sub.endpoint.clone())
            .header("Authorization", authorization)
            .header("TTL", "86400")
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .body(sub.encrypt(payload)?)
            .build()?)
    }

    pub async fn send(&self, request: Request) -> Option<u16> {
        self.client
            .execute(request)
            .await
            .ok()
            .map(|r| r.status().as_u16())
    }
}

fn now_ms() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}

pub struct Subscription {
    endpoint: Url,
    public: Vec<u8>,
    auth: Vec<u8>,
}

impl Subscription {
    pub fn parse(value: &Value) -> Result<Self> {
        let raw = value["endpoint"].as_str().unwrap_or_default();
        ensure!(raw.len() <= 4096);
        let endpoint = Url::parse(raw)?;
        let host = endpoint.host_str().unwrap_or_default();
        // A paired app may submit arbitrary JSON; never let it choose an arbitrary outbound host.
        ensure!(
            endpoint.scheme() == "https"
                && endpoint.port().is_none()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.fragment().is_none()
                && endpoint.path().len() > 1
                && (matches!(
                    host,
                    "fcm.googleapis.com"
                        | "updates.push.services.mozilla.com"
                        | "web.push.apple.com"
                ) || host.ends_with(".push.apple.com")
                    || host.ends_with(".notify.windows.com"))
        );
        ensure!(
            value["expirationTime"].is_null()
                || value["expirationTime"].as_u64().unwrap_or_default() > now_ms()?
        );
        let keys = &value["keys"];
        let public = B64.decode(keys["p256dh"].as_str().unwrap_or_default())?;
        let auth = B64.decode(keys["auth"].as_str().unwrap_or_default())?;
        ensure!(public.len() == 65 && public[0] == 4 && auth.len() == 16);
        Ok(Self {
            endpoint,
            public,
            auth,
        })
    }

    fn agree(&self) -> Result<(Vec<u8>, Vec<u8>)> {
        let secret = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new())
            .map_err(crypto_error)?;
        let public = secret.compute_public_key().map_err(crypto_error)?;
        let peer = UnparsedPublicKey::new(&ECDH_P256, &self.public);
        let shared =
            agree_ephemeral(secret, &peer, |bytes| bytes.to_vec()).map_err(crypto_error)?;
        Ok((public.as_ref().to_vec(), shared))
    }

    pub fn validate(value: &Value) -> Result<()> {
        Self::parse(value)?.agree()?;
        Ok(())
    }

    // RFC 8291 §3.4 and RFC 8188 single-record framing.
    fn encrypt(&self, payload: &[u8]) -> Result<Vec<u8>> {
        ensure!(payload.len() <= 3993);
        let (public, shared) = self.agree()?;
        let mut salt = [0; 16];
        SystemRandom::new().fill(&mut salt).map_err(crypto_error)?;
        let ikm = derive::<32>(
            &self.auth,
            &shared,
            &[b"WebPush: info\0", &self.public, &public],
        )?;
        let key = derive::<16>(&salt, &ikm, &[b"Content-Encoding: aes128gcm\0"])?;
        let nonce = derive(&salt, &ikm, &[b"Content-Encoding: nonce\0"])?;
        let cipher = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).map_err(crypto_error)?);
        let mut record = payload.to_vec();
        record.push(2);
        cipher
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut record,
            )
            .map_err(crypto_error)?;
        let mut body = salt.to_vec();
        body.extend_from_slice(&4096_u32.to_be_bytes());
        body.push(65);
        body.extend(public);
        body.extend(record);
        Ok(body)
    }
}

fn derive<const N: usize>(salt: &[u8], input: &[u8], info: &[&[u8]]) -> Result<[u8; N]> {
    struct Length(usize);
    impl KeyType for Length {
        fn len(&self) -> usize {
            self.0
        }
    }
    let mut output = [0; N];
    Salt::new(HKDF_SHA256, salt)
        .extract(input)
        .expand(info, Length(N))
        .map_err(crypto_error)?
        .fill(&mut output)
        .map_err(crypto_error)?;
    Ok(output)
}
