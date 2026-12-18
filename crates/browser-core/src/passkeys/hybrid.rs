//! FIDO2 Hybrid / caBLE v2 (Cross-Device Authentication via QR + BLE + WSS Tunnel).
//!
//! When the app is not signed with Apple's restricted browser passkey entitlement,
//! this lets the user authenticate with a passkey on their phone (iOS/Android):
//! 1. Generates a `FIDO:/...` QR code containing an ephemeral P-256 key and 16-byte secret.
//! 2. Listens via BLE (`0xFFF9`) for the phone's encrypted proximity advertisement.
//! 3. Connects to the caBLE WebSocket tunnel, runs Noise `KNpsk0`, and exchanges CTAP2 CBOR.

use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use aes::Aes256;
use aes::cipher::{BlockDecrypt, KeyInit};
use aes_gcm::{AeadInPlace, Aes256Gcm, Nonce};
use btleplug::api::{Central, Manager as _, ScanFilter};
use btleplug::platform::Manager;
use futures::{SinkExt, StreamExt, channel::mpsc};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::{EncodedPoint, PublicKey, SecretKey};
use qrcode::QrCode;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};
use uuid::Uuid;

use super::WebAuthnError;
use super::authenticator::{ES256, client_data_json};
use super::origin::PageOrigin;
use super::wire::{
    AssertionResponse, AttestationResponse, CreationOptions, CredentialResponse,
    PublicKeyCredentialJson, RequestOptions, b64, unb64,
};

const KNOWN_TUNNEL_DOMAINS: [&str; 2] = ["cable.ua5v.com", "cable.auth.com"];
const FIDO_BLE_SERVICE_UUID: Uuid = Uuid::from_u128(0x0000_fff9_0000_1000_8000_0080_5f9b_34fb);
const NOISE_PROTOCOL_NAME: &[u8; 32] = b"Noise_KNpsk0_P256_AESGCM_SHA256\0";
const CRYPTER_PADDING_GRANULARITY: usize = 32;
const MAX_SEQUENCE: u32 = (1 << 24) - 1;

/// caBLE v2 wire message types (protocol revision >= 1).
const MSG_SHUTDOWN: u8 = 0x00;
const MSG_CTAP: u8 = 0x01;
const MSG_UPDATE: u8 = 0x02;

#[derive(Clone, Debug)]
pub struct QrMatrix {
    pub width: usize,
    /// Row-major dark modules (`true` = black, `false` = white).
    pub modules: Vec<bool>,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum HybridRequest {
    Create {
        rp_id: String,
        origin: String,
        challenge: Vec<u8>,
        options: CreationOptions,
    },
    Get {
        rp_id: String,
        origin: String,
        challenge: Vec<u8>,
        options: RequestOptions,
    },
}

impl HybridRequest {
    pub fn rp_id(&self) -> &str {
        match self {
            Self::Create { rp_id, .. } | Self::Get { rp_id, .. } => rp_id,
        }
    }

    pub fn is_create(&self) -> bool {
        matches!(self, Self::Create { .. })
    }
}

#[derive(Debug)]
pub enum HybridEvent {
    Status(String),
    Completed(Result<serde_json::Value, WebAuthnError>),
}

pub struct HybridCeremony {
    pub qr_url: String,
    pub qr: QrMatrix,
    pub rp_id: String,
    pub is_create: bool,
    pub events: mpsc::UnboundedReceiver<HybridEvent>,
    cancel_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl HybridCeremony {
    pub fn cancel(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for HybridCeremony {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn prepare_request(
    page_url: &str,
    is_create: bool,
    options_json: serde_json::Value,
) -> Result<HybridRequest, WebAuthnError> {
    let page = PageOrigin::from_url(page_url)?;

    if is_create {
        let options: CreationOptions = serde_json::from_value(options_json)
            .map_err(|e| WebAuthnError::type_error(format!("Invalid options: {e}")))?;
        let rp_id = page.rp_id(options.rp.id.as_deref())?;
        let challenge = unb64(&options.challenge)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| WebAuthnError::type_error("challenge must be base64url data"))?;
        Ok(HybridRequest::Create {
            rp_id,
            origin: page.origin,
            challenge,
            options,
        })
    } else {
        let options: RequestOptions = serde_json::from_value(options_json)
            .map_err(|e| WebAuthnError::type_error(format!("Invalid options: {e}")))?;
        let rp_id = page.rp_id(options.rp_id.as_deref())?;
        let challenge = unb64(&options.challenge)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| WebAuthnError::type_error("challenge must be base64url data"))?;
        Ok(HybridRequest::Get {
            rp_id,
            origin: page.origin,
            challenge,
            options,
        })
    }
}

/// Starts a background FIDO2 Hybrid / caBLE v2 ceremony and returns the QR code + event stream.
pub fn start_ceremony(request: HybridRequest) -> Result<HybridCeremony, WebAuthnError> {
    let mut qr_secret = [0u8; 16];
    OsRng.fill_bytes(&mut qr_secret);
    let identity_sk = SecretKey::random(&mut OsRng);
    let identity_pk: [u8; 33] = identity_sk
        .public_key()
        .to_encoded_point(true)
        .as_bytes()
        .try_into()
        .map_err(|_| WebAuthnError::unknown("Failed to encode ephemeral key"))?;

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let qr_url = encode_qr_url(&identity_pk, &qr_secret, now_secs, request.is_create());
    let code = QrCode::new(qr_url.as_bytes())
        .map_err(|e| WebAuthnError::unknown(format!("QR generation failed: {e}")))?;
    let width = code.width();
    let modules = code
        .to_colors()
        .into_iter()
        .map(|c| c == qrcode::Color::Dark)
        .collect();

    let rp_id = request.rp_id().to_string();
    let is_create = request.is_create();
    let (ev_tx, ev_rx) = mpsc::unbounded();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();

    std::thread::Builder::new()
        .name("fido-hybrid".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ev_tx.unbounded_send(HybridEvent::Completed(Err(
                        WebAuthnError::unknown(format!("Runtime error: {e}")),
                    )));
                    return;
                }
            };
            rt.block_on(async move {
                tokio::select! {
                    _ = cancel_rx => {}
                    res = run_hybrid_flow(request, qr_secret, identity_sk, ev_tx.clone()) => {
                        let _ = ev_tx.unbounded_send(HybridEvent::Completed(res));
                    }
                }
            });
        })
        .map_err(|e| WebAuthnError::unknown(format!("Failed to spawn hybrid thread: {e}")))?;

    Ok(HybridCeremony {
        qr_url,
        qr: QrMatrix { width, modules },
        rp_id,
        is_create,
        events: ev_rx,
        cancel_tx: Some(cancel_tx),
    })
}

#[repr(u32)]
#[derive(Clone, Copy)]
enum KeyPurpose {
    EidKey = 1,
    TunnelId = 2,
    Psk = 3,
}

fn derive_key<const N: usize>(secret: &[u8], salt: Option<&[u8]>, purpose: KeyPurpose) -> [u8; N] {
    let hk = Hkdf::<Sha256>::new(salt, secret);
    let mut out = [0u8; N];
    let info = (purpose as u32).to_le_bytes();
    let _ = hk.expand(&info, &mut out);
    out
}

fn encode_qr_url(
    compressed_pub: &[u8; 33],
    qr_secret: &[u8; 16],
    timestamp_secs: i64,
    is_create: bool,
) -> String {
    use ciborium::value::Value;
    let op = if is_create { "mc" } else { "ga" };
    // Matches Chromium `device::cablev2::qr::Encode` (`supports_linking = false` for WebAuthn).
    let map = Value::Map(vec![
        (
            Value::Integer(0.into()),
            Value::Bytes(compressed_pub.to_vec()),
        ),
        (Value::Integer(1.into()), Value::Bytes(qr_secret.to_vec())),
        (
            Value::Integer(2.into()),
            Value::Integer((KNOWN_TUNNEL_DOMAINS.len() as u64).into()),
        ),
        (
            Value::Integer(3.into()),
            Value::Integer(timestamp_secs.into()),
        ),
        (Value::Integer(4.into()), Value::Bool(false)),
        (Value::Integer(5.into()), Value::Text(op.into())),
    ]);
    let mut cbor = Vec::new();
    let _ = ciborium::ser::into_writer(&map, &mut cbor);
    format!("FIDO:/{}", digit_encode(&cbor))
}

fn digit_encode(bytes: &[u8]) -> String {
    const CHUNK_DIGITS: [usize; 7] = [0, 3, 5, 8, 10, 13, 15];
    let mut out = String::with_capacity((bytes.len() / 7 + 1) * 17);
    for chunk in bytes.chunks(7) {
        let mut buf = [0u8; 8];
        buf[..chunk.len()].copy_from_slice(chunk);
        let val = u64::from_le_bytes(buf);
        let width = if chunk.len() == 7 {
            17
        } else {
            CHUNK_DIGITS[chunk.len()]
        };
        out.push_str(&format!("{val:0width$}"));
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
struct DecryptedAdvert {
    /// The 16-byte decrypted EID block (`CableEidArray`), used as the salt for `kPSK`.
    plaintext_eid: [u8; 16],
    nonce: [u8; 10],
    routing_id: [u8; 3],
    tunnel_domain: String,
}

fn decrypt_advert(eid_key: &[u8; 64], data: &[u8]) -> Option<DecryptedAdvert> {
    if data.len() != 20 {
        return None;
    }
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&eid_key[32..64]).ok()?;
    mac.update(&data[..16]);
    let tag = mac.finalize().into_bytes();
    if tag[..4] != data[16..20] {
        return None;
    }
    let cipher = Aes256::new_from_slice(&eid_key[..32]).ok()?;
    let mut block = aes::Block::clone_from_slice(&data[..16]);
    cipher.decrypt_block(&mut block);
    if block[0] != 0 {
        return None;
    }
    let mut plaintext_eid = [0u8; 16];
    plaintext_eid.copy_from_slice(&block);

    // CTAP 2.2 §11.3.2: 1-byte zero, 10-byte nonce, 3-byte routing_id, 2-byte encoded tunnel domain.
    let mut nonce = [0u8; 10];
    nonce.copy_from_slice(&plaintext_eid[1..11]);
    let mut routing_id = [0u8; 3];
    routing_id.copy_from_slice(&plaintext_eid[11..14]);
    let encoded_domain = u16::from_le_bytes([plaintext_eid[14], plaintext_eid[15]]);
    let tunnel_domain = decode_tunnel_domain(encoded_domain)?;
    Some(DecryptedAdvert {
        plaintext_eid,
        nonce,
        routing_id,
        tunnel_domain,
    })
}

fn decode_tunnel_domain(encoded: u16) -> Option<String> {
    if (encoded as usize) < 256 {
        return KNOWN_TUNNEL_DOMAINS
            .get(encoded as usize)
            .map(|s| (*s).to_string());
    }
    // Chromium `tunnelserver::DecodeDomain`: [28-byte prefix][2-byte LE domain][1-byte NUL].
    const TLDS: [&str; 4] = [".com", ".org", ".net", ".info"];
    const BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut hasher = Sha256::new();
    hasher.update(b"caBLEv2 tunnel server domain");
    hasher.update(encoded.to_le_bytes());
    hasher.update([0u8]);
    let digest: [u8; 32] = hasher.finalize().into();
    let mut v = u64::from_le_bytes(digest[..8].try_into().unwrap());
    let tld = TLDS[(v & 3) as usize];
    v >>= 2;
    let mut out = String::from("cable.");
    while v != 0 {
        out.push(BASE32[(v & 31) as usize] as char);
        v >>= 5;
    }
    out.push_str(tld);
    Some(out)
}

async fn run_hybrid_flow(
    request: HybridRequest,
    qr_secret: [u8; 16],
    identity_sk: SecretKey,
    ev_tx: mpsc::UnboundedSender<HybridEvent>,
) -> Result<serde_json::Value, WebAuthnError> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
    let _ = ev_tx.unbounded_send(HybridEvent::Status(
        "Scan the QR code with your phone, waiting for Bluetooth proximity…".into(),
    ));

    let eid_key: [u8; 64] = derive_key(&qr_secret, None, KeyPurpose::EidKey);
    let advert = wait_for_ble_advert(&eid_key).await?;

    let _ = ev_tx.unbounded_send(HybridEvent::Status(format!(
        "Phone detected nearby — connecting to {}…",
        advert.tunnel_domain
    )));

    let tunnel_id: [u8; 16] = derive_key(&qr_secret, None, KeyPurpose::TunnelId);
    let routing_hex = hex::encode(&advert.routing_id);
    let tunnel_hex = hex::encode(&tunnel_id);
    let ws_url = format!(
        "wss://{}/cable/connect/{routing_hex}/{tunnel_hex}",
        advert.tunnel_domain
    );
    tracing::info!(ws_url = %ws_url, "hybrid: connecting to caBLE tunnel");

    let mut req = ws_url
        .into_client_request()
        .map_err(|e| WebAuthnError::unknown(format!("Invalid tunnel URL: {e}")))?;
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static("fido.cable"),
    );

    let (mut ws, resp) = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio_tungstenite::connect_async(req),
    )
    .await
    .map_err(|_| {
        WebAuthnError::unknown(format!("Timed out connecting to {}", advert.tunnel_domain))
    })?
    .map_err(|e| WebAuthnError::unknown(format!("Tunnel connection failed: {e}")))?;

    let has_connect_signal = resp.headers().contains_key("x-cable-connect-signal");
    tracing::info!(
        status = ?resp.status(),
        has_connect_signal,
        "hybrid: tunnel WebSocket connected"
    );

    let _ = ev_tx.unbounded_send(HybridEvent::Status(
        "Securing encrypted channel with your phone…".into(),
    ));

    // Chromium `FidoTunnelDevice`: PSK is derived using the 16-byte decrypted EID block as salt.
    let psk: [u8; 32] = derive_key(&qr_secret, Some(&advert.plaintext_eid), KeyPurpose::Psk);
    let (handshake_state, msg1) = noise_initiator_msg1(&identity_sk, &psk)?;

    // Desktop (initiator) sends Noise KNpsk0 msg 1: [65-byte e_desktop || 16-byte tag].
    ws.send(Message::Binary(msg1.into()))
        .await
        .map_err(|e| WebAuthnError::unknown(format!("Handshake send failed: {e}")))?;
    tracing::info!("hybrid: sent Noise KNpsk0 msg 1, waiting for phone reply");

    // Phone (responder) sends Noise KNpsk0 msg 2: [65-byte e_phone || 16-byte tag].
    let mut expect_connect_signal = has_connect_signal;
    let msg2_bytes = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Binary(b))) => {
                    if expect_connect_signal && b.as_ref() == [0u8] {
                        tracing::debug!("hybrid: received caBLE connect signal");
                        expect_connect_signal = false;
                        continue;
                    }
                    tracing::info!(len = b.len(), "hybrid: received binary handshake msg 2");
                    return Ok(b);
                }
                Some(Ok(Message::Text(t))) => {
                    tracing::info!(text = %t, "hybrid: received text frame");
                }
                Some(Ok(Message::Ping(p))) => {
                    let _ = ws.send(Message::Pong(p)).await;
                }
                Some(Ok(Message::Close(frame))) => {
                    let reason = frame
                        .map(|f| format!("{} ({})", f.code, f.reason))
                        .unwrap_or_else(|| "no reason".into());
                    tracing::warn!(reason = %reason, "hybrid: tunnel closed before handshake");
                    return Err(WebAuthnError::unknown(format!(
                        "Tunnel closed before handshake: {reason}"
                    )));
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "hybrid: tunnel read error");
                    return Err(WebAuthnError::unknown(format!("Tunnel read error: {e}")));
                }
                None => {
                    tracing::warn!("hybrid: tunnel stream ended before handshake");
                    return Err(WebAuthnError::unknown("Tunnel closed before handshake"));
                }
            }
        }
    })
    .await
    .map_err(|_| WebAuthnError::unknown("Timed out waiting for phone handshake"))??;

    let mut crypter = noise_initiator_finish(handshake_state, &msg2_bytes)?;
    tracing::info!("hybrid: Noise KNpsk0 handshake succeeded, waiting for post-handshake message");

    // Phone immediately sends a post-handshake CBOR map containing `getInfo` under key 1.
    let post_handshake_bytes = recv_decrypted(&mut ws, &mut crypter).await?;
    let post_handshake = parse_post_handshake(&post_handshake_bytes)?;
    tracing::info!(
        protocol_revision = post_handshake.protocol_revision,
        supports_uv = post_handshake.supports_uv,
        "hybrid: post-handshake message processed"
    );

    let _ = ev_tx.unbounded_send(HybridEvent::Status(
        "Approve the passkey prompt on your phone…".into(),
    ));

    let (client_data, ctap_cmd) = build_ctap_request(&request, post_handshake.supports_uv)?;
    let mut outbound = Vec::with_capacity(1 + ctap_cmd.len());
    if post_handshake.protocol_revision >= 1 {
        outbound.push(MSG_CTAP);
    }
    outbound.extend_from_slice(&ctap_cmd);
    send_encrypted(&mut ws, &mut crypter, &outbound).await?;
    tracing::info!("hybrid: sent CTAP2 command to phone, waiting for user approval");

    let ctap_reply = loop {
        let mut msg = recv_decrypted(&mut ws, &mut crypter).await?;
        if post_handshake.protocol_revision >= 1 {
            if msg.is_empty() {
                return Err(WebAuthnError::unknown("Empty caBLE frame from phone"));
            }
            let msg_type = msg.remove(0);
            match msg_type {
                MSG_CTAP => break msg,
                MSG_UPDATE => {
                    tracing::debug!("hybrid: ignoring caBLE linking update frame");
                    continue;
                }
                other => {
                    return Err(WebAuthnError::unknown(format!(
                        "Unexpected caBLE message type: 0x{other:02x}"
                    )));
                }
            }
        } else {
            break msg;
        }
    };

    // Politely send shutdown alert so the phone dismisses its passkey sheet immediately.
    if post_handshake.protocol_revision >= 1 {
        let _ = send_encrypted(&mut ws, &mut crypter, &[MSG_SHUTDOWN]).await;
    }
    let _ = ws.close(None).await;

    if ctap_reply.is_empty() {
        return Err(WebAuthnError::unknown("Empty CTAP2 response from phone"));
    }
    if ctap_reply[0] != 0x00 {
        tracing::warn!(
            ctap_status = format!("0x{:02x}", ctap_reply[0]),
            "hybrid: phone returned non-zero CTAP2 status"
        );
        return Err(WebAuthnError::not_allowed());
    }

    tracing::info!("hybrid: received CTAP2_OK response from phone");
    let cred_json = parse_ctap_response(&request, &client_data, &ctap_reply[1..])?;
    serde_json::to_value(cred_json)
        .map_err(|e| WebAuthnError::unknown(format!("Serialization error: {e}")))
}

async fn wait_for_ble_advert(eid_key: &[u8; 64]) -> Result<DecryptedAdvert, WebAuthnError> {
    let manager = Manager::new()
        .await
        .map_err(|e| WebAuthnError::unknown(format!("Bluetooth unavailable: {e}")))?;
    let adapters = manager
        .adapters()
        .await
        .map_err(|e| WebAuthnError::unknown(format!("Bluetooth adapter error: {e}")))?;
    let central = adapters
        .into_iter()
        .next()
        .ok_or_else(|| WebAuthnError::unknown("No Bluetooth adapter found"))?;

    let mut events = central
        .events()
        .await
        .map_err(|e| WebAuthnError::unknown(format!("Bluetooth scan error: {e}")))?;
    central
        .start_scan(ScanFilter {
            services: vec![FIDO_BLE_SERVICE_UUID],
        })
        .await
        .map_err(|e| {
            WebAuthnError::unknown(format!(
                "Bluetooth scan failed (check Bluetooth permission): {e}"
            ))
        })?;

    let timeout = tokio::time::sleep(std::time::Duration::from_secs(120));
    tokio::pin!(timeout);

    loop {
        tokio::select! {
            _ = &mut timeout => {
                let _ = central.stop_scan().await;
                return Err(WebAuthnError::not_allowed());
            }
            ev = events.next() => {
                if let Some(btleplug::api::CentralEvent::ServiceDataAdvertisement { service_data, .. }) = ev
                    && let Some(bytes) = service_data.get(&FIDO_BLE_SERVICE_UUID)
                    && let Some(decoded) = decrypt_advert(eid_key, bytes)
                {
                    let _ = central.stop_scan().await;
                    return Ok(decoded);
                }
            }
        }
    }
}

/// Matches Chromium `device::cablev2::Crypter` (32-byte block padding + 12-byte big-endian nonce).
struct TunnelCipher {
    read_key: [u8; 32],
    write_key: [u8; 32],
    read_seq: u32,
    write_seq: u32,
}

impl TunnelCipher {
    fn construct_nonce(seq: u32) -> Result<[u8; 12], WebAuthnError> {
        if seq > MAX_SEQUENCE {
            return Err(WebAuthnError::unknown("caBLE sequence number overflow"));
        }
        let mut nonce = [0u8; 12];
        nonce[8..12].copy_from_slice(&seq.to_be_bytes());
        Ok(nonce)
    }

    fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, WebAuthnError> {
        let nonce_bytes = Self::construct_nonce(self.write_seq)?;
        self.write_seq += 1;

        let padded_size = (plaintext.len() + 1 + (CRYPTER_PADDING_GRANULARITY - 1))
            & !(CRYPTER_PADDING_GRANULARITY - 1);
        let num_zeros = padded_size - plaintext.len() - 1;

        let mut buf = Vec::with_capacity(padded_size + 16);
        buf.extend_from_slice(plaintext);
        buf.resize(padded_size, 0);
        buf[padded_size - 1] = num_zeros as u8;

        let cipher = Aes256Gcm::new_from_slice(&self.write_key)
            .map_err(|_| WebAuthnError::unknown("Cipher init failed"))?;
        cipher
            .encrypt_in_place(Nonce::from_slice(&nonce_bytes), b"", &mut buf)
            .map_err(|_| WebAuthnError::unknown("Encrypt failed"))?;
        Ok(buf)
    }

    fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, WebAuthnError> {
        let nonce_bytes = Self::construct_nonce(self.read_seq)?;
        let cipher = Aes256Gcm::new_from_slice(&self.read_key)
            .map_err(|_| WebAuthnError::unknown("Cipher init failed"))?;
        let mut buf = ciphertext.to_vec();
        cipher
            .decrypt_in_place(Nonce::from_slice(&nonce_bytes), b"", &mut buf)
            .map_err(|_| WebAuthnError::unknown("Decrypt failed"))?;
        self.read_seq += 1;

        if buf.is_empty() {
            return Err(WebAuthnError::unknown("Empty decrypted caBLE message"));
        }
        let pad_len = buf[buf.len() - 1] as usize;
        if pad_len + 1 > buf.len() {
            return Err(WebAuthnError::unknown("Invalid caBLE padding length"));
        }
        buf.truncate(buf.len() - pad_len - 1);
        Ok(buf)
    }
}

fn hkdf2(ck: &[u8; 32], ikm: &[u8]) -> ([u8; 32], [u8; 32]) {
    let hk = Hkdf::<Sha256>::new(Some(ck), ikm);
    let mut out = [0u8; 64];
    let _ = hk.expand(b"", &mut out);
    let mut k1 = [0u8; 32];
    let mut k2 = [0u8; 32];
    k1.copy_from_slice(&out[..32]);
    k2.copy_from_slice(&out[32..]);
    (k1, k2)
}

fn hkdf3(ck: &[u8; 32], ikm: &[u8]) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let hk = Hkdf::<Sha256>::new(Some(ck), ikm);
    let mut out = [0u8; 96];
    let _ = hk.expand(b"", &mut out);
    let mut k1 = [0u8; 32];
    let mut k2 = [0u8; 32];
    let mut k3 = [0u8; 32];
    k1.copy_from_slice(&out[..32]);
    k2.copy_from_slice(&out[32..64]);
    k3.copy_from_slice(&out[64..]);
    (k1, k2, k3)
}

struct InitiatorState {
    h: [u8; 32],
    ck: [u8; 32],
    identity_sk: SecretKey,
    e_desk_sk: SecretKey,
}

fn mix_hash(h: &mut [u8; 32], data: &[u8]) {
    let mut hasher = Sha256::new();
    hasher.update(*h);
    hasher.update(data);
    *h = hasher.finalize().into();
}

/// Builds Chromium-identical `HandshakeInitiator::BuildInitialMessage` for QR-initiated `KNpsk0`.
fn noise_initiator_msg1(
    identity_sk: &SecretKey,
    psk: &[u8; 32],
) -> Result<(InitiatorState, Vec<u8>), WebAuthnError> {
    // 1. Noise::Init(kKNpsk0): zero-padded 32-byte protocol name, unhashed.
    let mut ck = *NOISE_PROTOCOL_NAME;
    let mut h = ck;

    // 2. 1-byte QR prologue (`[1u8]`).
    mix_hash(&mut h, &[1u8]);

    // 3. Initiator static public key pre-message (65-byte uncompressed X9.62 point).
    let id_pub = identity_sk.public_key().to_encoded_point(false);
    mix_hash(&mut h, id_pub.as_bytes());

    // 4. `psk` token: MixKeyAndHash(psk).
    let (new_ck, temp_h, _k_psk) = hkdf3(&ck, psk);
    ck = new_ck;
    mix_hash(&mut h, &temp_h);

    // 5. `e` token: MixHash(e_pub), MixKey(e_pub).
    let e_desk_sk = SecretKey::random(&mut OsRng);
    let e_desk_pub = e_desk_sk.public_key().to_encoded_point(false);
    let e_desk_bytes = e_desk_pub.as_bytes();
    mix_hash(&mut h, e_desk_bytes);
    let (new_ck, k1) = hkdf2(&ck, e_desk_bytes);
    ck = new_ck;

    // 6. EncryptAndHash(&[]) -> 16-byte AES-256-GCM tag with nonce 0 and AAD = h.
    let cipher1 = Aes256Gcm::new_from_slice(&k1)
        .map_err(|_| WebAuthnError::unknown("Noise cipher1 init failed"))?;
    let mut ct1 = Vec::new();
    cipher1
        .encrypt_in_place(Nonce::from_slice(&[0u8; 12]), &h, &mut ct1)
        .map_err(|_| WebAuthnError::unknown("Handshake msg1 encrypt failed"))?;
    mix_hash(&mut h, &ct1);

    let mut msg1 = Vec::with_capacity(e_desk_bytes.len() + ct1.len());
    msg1.extend_from_slice(e_desk_bytes);
    msg1.extend_from_slice(&ct1);

    Ok((
        InitiatorState {
            h,
            ck,
            identity_sk: identity_sk.clone(),
            e_desk_sk,
        },
        msg1,
    ))
}

/// Processes Chromium-identical `HandshakeInitiator::ProcessResponse` (`81` bytes: `65 + 16`).
fn noise_initiator_finish(
    mut st: InitiatorState,
    msg2: &[u8],
) -> Result<TunnelCipher, WebAuthnError> {
    if msg2.len() != 65 + 16 {
        return Err(WebAuthnError::unknown(format!(
            "Handshake msg2 wrong length ({} bytes)",
            msg2.len()
        )));
    }
    let e_phone_bytes = &msg2[..65];
    let ct2 = &msg2[65..];

    let e_point = EncodedPoint::from_bytes(e_phone_bytes)
        .map_err(|_| WebAuthnError::unknown("Invalid ephemeral point in msg2"))?;
    let e_phone_pk = Option::<PublicKey>::from(PublicKey::from_encoded_point(&e_point))
        .ok_or_else(|| WebAuthnError::unknown("Invalid P-256 point in msg2"))?;

    // Message 2: <- e, ee, se
    mix_hash(&mut st.h, e_phone_bytes);
    let (new_ck, _k_e) = hkdf2(&st.ck, e_phone_bytes);
    st.ck = new_ck;

    let shared_ee = diffie_hellman(st.e_desk_sk.to_nonzero_scalar(), e_phone_pk.as_affine());
    let (new_ck, _k_ee) = hkdf2(&st.ck, shared_ee.raw_secret_bytes());
    st.ck = new_ck;

    let shared_se = diffie_hellman(st.identity_sk.to_nonzero_scalar(), e_phone_pk.as_affine());
    let (new_ck, k2) = hkdf2(&st.ck, shared_se.raw_secret_bytes());
    st.ck = new_ck;

    let cipher2 = Aes256Gcm::new_from_slice(&k2)
        .map_err(|_| WebAuthnError::unknown("Noise cipher2 init failed"))?;
    let mut payload = ct2.to_vec();
    cipher2
        .decrypt_in_place(Nonce::from_slice(&[0u8; 12]), &st.h, &mut payload)
        .map_err(|_| WebAuthnError::unknown("Handshake msg2 authentication failed"))?;
    if !payload.is_empty() {
        return Err(WebAuthnError::unknown("Non-empty handshake msg2 plaintext"));
    }
    mix_hash(&mut st.h, ct2);

    // Initiator `traffic_keys()`: (write_key, read_key).
    let (write_key, read_key) = hkdf2(&st.ck, &[]);
    Ok(TunnelCipher {
        read_key,
        write_key,
        read_seq: 0,
        write_seq: 0,
    })
}

struct PostHandshakeInfo {
    protocol_revision: u8,
    supports_uv: bool,
}

fn read_exact_cbor_map(
    bytes: &[u8],
) -> Option<Vec<(ciborium::value::Value, ciborium::value::Value)>> {
    let mut cursor = Cursor::new(bytes);
    let val: ciborium::value::Value = ciborium::de::from_reader(&mut cursor).ok()?;
    if cursor.position() as usize != bytes.len() {
        return None;
    }
    match val {
        ciborium::value::Value::Map(m) => Some(m),
        _ => None,
    }
}

fn decode_padded_cbor_map(
    bytes: &[u8],
) -> Option<Vec<(ciborium::value::Value, ciborium::value::Value)>> {
    // Try 16-bit LE trailing padding length first, then legacy 8-bit padding length.
    if bytes.len() >= 2 {
        let pad16 = u16::from_le_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]]) as usize;
        if pad16 + 2 <= bytes.len()
            && let Some(m) = read_exact_cbor_map(&bytes[..bytes.len() - pad16 - 2])
        {
            return Some(m);
        }
    }
    if !bytes.is_empty() {
        let pad8 = bytes[bytes.len() - 1] as usize;
        if pad8 < bytes.len()
            && let Some(m) = read_exact_cbor_map(&bytes[..bytes.len() - pad8 - 1])
        {
            return Some(m);
        }
    }
    None
}

fn parse_post_handshake(decrypted: &[u8]) -> Result<PostHandshakeInfo, WebAuthnError> {
    use ciborium::value::Value;

    let (protocol_revision, map) = if let Some(m) = read_exact_cbor_map(decrypted) {
        (1u8, m)
    } else if let Some(m) = decode_padded_cbor_map(decrypted) {
        (0u8, m)
    } else {
        return Err(WebAuthnError::unknown(
            "Failed to decode caBLE post-handshake CBOR map",
        ));
    };

    let get_info_bytes = map.iter().find_map(|(k, v)| match (k, v) {
        (Value::Integer(i), Value::Bytes(b)) if i128::from(*i) == 1 => Some(b.as_slice()),
        _ => None,
    });

    let supports_uv = get_info_bytes
        .and_then(|b| ciborium::de::from_reader::<Value, _>(b).ok())
        .and_then(|v| v.into_map().ok())
        .and_then(|info_map| {
            info_map.into_iter().find_map(|(k, v)| match (k, v) {
                (Value::Integer(i), Value::Map(opts)) if i128::from(i) == 4 => Some(opts),
                _ => None,
            })
        })
        .and_then(|opts| {
            opts.into_iter().find_map(|(k, v)| match (k, v) {
                (Value::Text(s), Value::Bool(b)) if s == "uv" => Some(b),
                _ => None,
            })
        })
        .unwrap_or(false);

    Ok(PostHandshakeInfo {
        protocol_revision,
        supports_uv,
    })
}

async fn send_encrypted<S>(
    ws: &mut S,
    crypter: &mut TunnelCipher,
    plaintext: &[u8],
) -> Result<(), WebAuthnError>
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let sealed = crypter.seal(plaintext)?;
    ws.send(Message::Binary(sealed.into()))
        .await
        .map_err(|e| WebAuthnError::unknown(format!("Tunnel send failed: {e}")))
}

async fn recv_decrypted<S>(ws: &mut S, crypter: &mut TunnelCipher) -> Result<Vec<u8>, WebAuthnError>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Binary(b))) => return crypter.open(&b),
                Some(Ok(Message::Ping(p))) => {
                    let _ = ws.send(Message::Pong(p)).await;
                }
                Some(Ok(Message::Close(frame))) => {
                    let reason = frame
                        .map(|f| format!("{} ({})", f.code, f.reason))
                        .unwrap_or_else(|| "no reason".into());
                    return Err(WebAuthnError::unknown(format!("Tunnel closed: {reason}")));
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => {
                    return Err(WebAuthnError::unknown(format!("Tunnel recv error: {e}")));
                }
                None => return Err(WebAuthnError::unknown("Tunnel closed unexpectedly")),
            }
        }
    })
    .await
    .map_err(|_| WebAuthnError::unknown("Timed out waiting for phone response"))?
}

fn build_ctap_request(
    request: &HybridRequest,
    device_supports_uv: bool,
) -> Result<(Vec<u8>, Vec<u8>), WebAuthnError> {
    use ciborium::value::Value;
    match request {
        HybridRequest::Create {
            rp_id,
            origin,
            challenge,
            options,
        } => {
            let client_data = client_data_json("webauthn.create", challenge, origin);
            let hash: [u8; 32] = Sha256::digest(&client_data).into();
            let user_id =
                unb64(&options.user.id).unwrap_or_else(|| options.user.id.as_bytes().to_vec());

            let params: Vec<Value> = if options.pub_key_cred_params.is_empty() {
                vec![
                    Value::Map(vec![
                        (Value::Text("alg".into()), Value::Integer(ES256.into())),
                        (Value::Text("type".into()), Value::Text("public-key".into())),
                    ]),
                    Value::Map(vec![
                        (Value::Text("alg".into()), Value::Integer((-257).into())),
                        (Value::Text("type".into()), Value::Text("public-key".into())),
                    ]),
                ]
            } else {
                options
                    .pub_key_cred_params
                    .iter()
                    .map(|p| {
                        Value::Map(vec![
                            (Value::Text("alg".into()), Value::Integer(p.alg.into())),
                            (Value::Text("type".into()), Value::Text(p.kind.clone())),
                        ])
                    })
                    .collect()
            };

            let rp_name = if options.rp.name.trim().is_empty() {
                rp_id.clone()
            } else {
                options.rp.name.clone()
            };

            // CTAP2 canonical CBOR requires integer keys sorted strictly ascending (1, 2, 3, 4, 5, 7)
            // and string keys sorted by byte length then lexicographically ("id" < "name" < "displayName").
            let mut entries = vec![
                (Value::Integer(1.into()), Value::Bytes(hash.to_vec())),
                (
                    Value::Integer(2.into()),
                    Value::Map(vec![
                        (Value::Text("id".into()), Value::Text(rp_id.clone())),
                        (Value::Text("name".into()), Value::Text(rp_name)),
                    ]),
                ),
                (
                    Value::Integer(3.into()),
                    Value::Map(vec![
                        (Value::Text("id".into()), Value::Bytes(user_id)),
                        (
                            Value::Text("name".into()),
                            Value::Text(options.user.name.clone()),
                        ),
                        (
                            Value::Text("displayName".into()),
                            Value::Text(options.user.display_name.clone()),
                        ),
                    ]),
                ),
                (Value::Integer(4.into()), Value::Array(params)),
            ];

            if !options.exclude_credentials.is_empty() {
                let excl: Vec<Value> = options
                    .exclude_credentials
                    .iter()
                    .filter_map(|c| {
                        Some(Value::Map(vec![
                            (Value::Text("id".into()), Value::Bytes(unb64(&c.id)?)),
                            (Value::Text("type".into()), Value::Text("public-key".into())),
                        ]))
                    })
                    .collect();
                if !excl.is_empty() {
                    entries.push((Value::Integer(5.into()), Value::Array(excl)));
                }
            }

            let mut opt_map = Vec::new();
            let rk_discouraged =
                options.authenticator_selection.resident_key.as_deref() == Some("discouraged");
            if !rk_discouraged {
                opt_map.push((Value::Text("rk".into()), Value::Bool(true)));
            }
            let uv_required =
                options.authenticator_selection.user_verification.as_deref() == Some("required");
            if device_supports_uv && uv_required {
                opt_map.push((Value::Text("uv".into()), Value::Bool(true)));
            }
            if !opt_map.is_empty() {
                entries.push((Value::Integer(7.into()), Value::Map(opt_map)));
            }

            let mut cmd = vec![0x01u8]; // authenticatorMakeCredential
            ciborium::ser::into_writer(&Value::Map(entries), &mut cmd)
                .map_err(|e| WebAuthnError::unknown(e.to_string()))?;
            Ok((client_data, cmd))
        }
        HybridRequest::Get {
            rp_id,
            origin,
            challenge,
            options,
        } => {
            let client_data = client_data_json("webauthn.get", challenge, origin);
            let hash: [u8; 32] = Sha256::digest(&client_data).into();

            // Ascending integer keys: 1, 2, 3 (optional), 5 (optional).
            let mut entries = vec![
                (Value::Integer(1.into()), Value::Text(rp_id.clone())),
                (Value::Integer(2.into()), Value::Bytes(hash.to_vec())),
            ];

            if !options.allow_credentials.is_empty() {
                let allow: Vec<Value> = options
                    .allow_credentials
                    .iter()
                    .filter_map(|c| {
                        Some(Value::Map(vec![
                            (Value::Text("id".into()), Value::Bytes(unb64(&c.id)?)),
                            (Value::Text("type".into()), Value::Text("public-key".into())),
                        ]))
                    })
                    .collect();
                if !allow.is_empty() {
                    entries.push((Value::Integer(3.into()), Value::Array(allow)));
                }
            }

            let uv_required = options.user_verification.as_deref() == Some("required");
            if device_supports_uv && uv_required {
                entries.push((
                    Value::Integer(5.into()),
                    Value::Map(vec![(Value::Text("uv".into()), Value::Bool(true))]),
                ));
            }

            let mut cmd = vec![0x02u8]; // authenticatorGetAssertion
            ciborium::ser::into_writer(&Value::Map(entries), &mut cmd)
                .map_err(|e| WebAuthnError::unknown(e.to_string()))?;
            Ok((client_data, cmd))
        }
    }
}

fn parse_ctap_response(
    request: &HybridRequest,
    client_data_json_bytes: &[u8],
    cbor_bytes: &[u8],
) -> Result<PublicKeyCredentialJson, WebAuthnError> {
    use ciborium::value::Value;
    let val: Value = ciborium::de::from_reader(cbor_bytes)
        .map_err(|e| WebAuthnError::unknown(format!("Invalid CTAP2 CBOR: {e}")))?;
    let map = val
        .as_map()
        .ok_or_else(|| WebAuthnError::unknown("CTAP2 response is not a map"))?;

    let get_field = |k: i128| -> Option<&Value> {
        map.iter().find_map(|(key, v)| match key {
            Value::Integer(i) if i128::from(*i) == k => Some(v),
            _ => None,
        })
    };

    match request {
        HybridRequest::Create { options, .. } => {
            let fmt = get_field(1)
                .and_then(|v| v.as_text())
                .unwrap_or("none")
                .to_string();
            let auth_data = get_field(2)
                .and_then(|v| v.as_bytes())
                .ok_or_else(|| WebAuthnError::unknown("Missing authData in MakeCredential"))?
                .clone();
            let att_stmt = get_field(3).cloned().unwrap_or_else(|| Value::Map(vec![]));

            // Extract credentialId from authData (32 rpIdHash + 1 flags + 4 signCount + 16 aaguid + 2 len).
            if auth_data.len() < 55 {
                return Err(WebAuthnError::unknown(
                    "authData too short for credentialId",
                ));
            }
            let id_len = u16::from_be_bytes([auth_data[53], auth_data[54]]) as usize;
            if auth_data.len() < 55 + id_len {
                return Err(WebAuthnError::unknown("Truncated credentialId in authData"));
            }
            let cred_id = &auth_data[55..55 + id_len];

            // RFC 7049 §3.9 canonical CBOR order: "fmt" (3) < "attStmt" (7) < "authData" (8).
            let att_obj_val = Value::Map(vec![
                (Value::Text("fmt".into()), Value::Text(fmt)),
                (Value::Text("attStmt".into()), att_stmt),
                (
                    Value::Text("authData".into()),
                    Value::Bytes(auth_data.clone()),
                ),
            ]);
            let mut att_obj = Vec::new();
            ciborium::ser::into_writer(&att_obj_val, &mut att_obj)
                .map_err(|e| WebAuthnError::unknown(e.to_string()))?;

            let client_extension_results = if options.extensions.cred_props {
                serde_json::json!({ "credProps": { "rk": true } })
            } else {
                serde_json::json!({})
            };

            let encoded_id = b64(cred_id);
            Ok(PublicKeyCredentialJson {
                id: encoded_id.clone(),
                raw_id: encoded_id,
                kind: "public-key",
                authenticator_attachment: "cross-platform",
                response: CredentialResponse::Attestation(AttestationResponse {
                    client_data_json: b64(client_data_json_bytes),
                    attestation_object: b64(&att_obj),
                    authenticator_data: b64(&auth_data),
                    transports: vec!["hybrid".into(), "internal".into()],
                    public_key: String::new(),
                    public_key_algorithm: ES256,
                }),
                client_extension_results,
            })
        }
        HybridRequest::Get { options, .. } => {
            // Per CTAP2 §6.2 (`SetResponseCredential` in Chromium): when `allowList` has a single
            // entry, the authenticator may omit key 1 (`credential`) from the response.
            let cred_id = get_field(1)
                .and_then(|v| v.as_map())
                .and_then(|m| {
                    m.iter()
                        .find_map(|(k, v)| match (k.as_text(), v.as_bytes()) {
                            (Some("id"), Some(b)) => Some(b.clone()),
                            _ => None,
                        })
                })
                .or_else(|| {
                    if options.allow_credentials.len() == 1 {
                        unb64(&options.allow_credentials[0].id)
                    } else {
                        None
                    }
                })
                .ok_or_else(|| WebAuthnError::unknown("Missing credential id in GetAssertion"))?;
            let auth_data = get_field(2)
                .and_then(|v| v.as_bytes())
                .ok_or_else(|| WebAuthnError::unknown("Missing authData in GetAssertion"))?
                .clone();
            let signature = get_field(3)
                .and_then(|v| v.as_bytes())
                .ok_or_else(|| WebAuthnError::unknown("Missing signature in GetAssertion"))?
                .clone();
            let user_handle = get_field(4).and_then(|v| v.as_map()).and_then(|m| {
                m.iter()
                    .find_map(|(k, v)| match (k.as_text(), v.as_bytes()) {
                        (Some("id"), Some(b)) => Some(b64(b)),
                        _ => None,
                    })
            });

            let encoded_id = b64(&cred_id);
            Ok(PublicKeyCredentialJson {
                id: encoded_id.clone(),
                raw_id: encoded_id,
                kind: "public-key",
                authenticator_attachment: "cross-platform",
                response: CredentialResponse::Assertion(AssertionResponse {
                    client_data_json: b64(client_data_json_bytes),
                    authenticator_data: b64(&auth_data),
                    signature: b64(&signature),
                    user_handle,
                }),
                client_extension_results: serde_json::json!({}),
            })
        }
    }
}

mod hex {
    pub fn encode(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncrypt;

    #[test]
    fn qr_url_has_fido_digit_prefix() {
        let pk = [0x02u8; 33];
        let secret = [0x11u8; 16];
        let url = encode_qr_url(&pk, &secret, 1_700_000_000, false);
        assert!(url.starts_with("FIDO:/"));
        assert!(url[6..].chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn advert_encrypt_and_decrypt_roundtrip() {
        let secret = [0x22u8; 16];
        let eid_key: [u8; 64] = derive_key(&secret, None, KeyPurpose::EidKey);

        let mut plain = [0u8; 16];
        plain[1..11].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        plain[11..14].copy_from_slice(&[0xaa, 0xbb, 0xcc]);
        plain[14..16].copy_from_slice(&1u16.to_le_bytes()); // cable.auth.com

        let cipher = Aes256::new_from_slice(&eid_key[..32]).unwrap();
        let mut block = aes::Block::clone_from_slice(&plain);
        cipher.encrypt_block(&mut block);

        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&eid_key[32..64]).unwrap();
        mac.update(&block);
        let tag = mac.finalize().into_bytes();

        let mut advert = Vec::with_capacity(20);
        advert.extend_from_slice(&block);
        advert.extend_from_slice(&tag[..4]);

        let decoded = decrypt_advert(&eid_key, &advert).unwrap();
        assert_eq!(decoded.plaintext_eid, plain);
        assert_eq!(decoded.nonce, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(decoded.routing_id, [0xaa, 0xbb, 0xcc]);
        assert_eq!(decoded.tunnel_domain, "cable.auth.com");
    }

    /// Reference port of Chromium `device::cablev2::RespondToHandshake` for QR `KNpsk0`.
    fn chromium_phone_respond(
        psk: &[u8; 32],
        peer_identity_x962: &[u8; 65],
        msg1: &[u8],
    ) -> (TunnelCipher, Vec<u8>) {
        assert_eq!(msg1.len(), 65 + 16);
        let (peer_e_bytes, ct1) = msg1.split_at(65);

        let mut ck = *NOISE_PROTOCOL_NAME;
        let mut h = ck;
        mix_hash(&mut h, &[1u8]);
        mix_hash(&mut h, peer_identity_x962);

        let (new_ck, temp_h, _k_psk) = hkdf3(&ck, psk);
        ck = new_ck;
        mix_hash(&mut h, &temp_h);

        mix_hash(&mut h, peer_e_bytes);
        let (new_ck, k1) = hkdf2(&ck, peer_e_bytes);
        ck = new_ck;

        let cipher1 = Aes256Gcm::new_from_slice(&k1).unwrap();
        let mut pt1 = ct1.to_vec();
        cipher1
            .decrypt_in_place(Nonce::from_slice(&[0u8; 12]), &h, &mut pt1)
            .expect("phone failed to authenticate msg1");
        assert!(pt1.is_empty());
        mix_hash(&mut h, ct1);

        let e_phone_sk = SecretKey::random(&mut OsRng);
        let e_phone_pub = e_phone_sk.public_key().to_encoded_point(false);
        let e_phone_bytes = e_phone_pub.as_bytes();
        mix_hash(&mut h, e_phone_bytes);
        let (new_ck, _) = hkdf2(&ck, e_phone_bytes);
        ck = new_ck;

        let peer_e_pk =
            PublicKey::from_encoded_point(&EncodedPoint::from_bytes(peer_e_bytes).unwrap())
                .unwrap();
        let shared_ee = diffie_hellman(e_phone_sk.to_nonzero_scalar(), peer_e_pk.as_affine());
        let (new_ck, _) = hkdf2(&ck, shared_ee.raw_secret_bytes());
        ck = new_ck;

        let peer_id_pk =
            PublicKey::from_encoded_point(&EncodedPoint::from_bytes(peer_identity_x962).unwrap())
                .unwrap();
        let shared_se = diffie_hellman(e_phone_sk.to_nonzero_scalar(), peer_id_pk.as_affine());
        let (new_ck, k2) = hkdf2(&ck, shared_se.raw_secret_bytes());
        ck = new_ck;

        let cipher2 = Aes256Gcm::new_from_slice(&k2).unwrap();
        let mut ct2 = Vec::new();
        cipher2
            .encrypt_in_place(Nonce::from_slice(&[0u8; 12]), &h, &mut ct2)
            .unwrap();
        mix_hash(&mut h, &ct2);

        let mut msg2 = Vec::with_capacity(65 + 16);
        msg2.extend_from_slice(e_phone_bytes);
        msg2.extend_from_slice(&ct2);

        // Responder `traffic_keys()`: (read_key, write_key).
        let (read_key, write_key) = hkdf2(&ck, &[]);
        (
            TunnelCipher {
                read_key,
                write_key,
                read_seq: 0,
                write_seq: 0,
            },
            msg2,
        )
    }

    #[test]
    fn noise_knpsk0_and_crypter_padding_roundtrip() {
        let qr_secret = [0x42u8; 16];
        let decrypted_eid = [0x00, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0xaa, 0xbb, 0xcc, 1, 0];
        let psk: [u8; 32] = derive_key(&qr_secret, Some(&decrypted_eid), KeyPurpose::Psk);

        let desktop_id_sk = SecretKey::random(&mut OsRng);
        let desktop_id_x962: [u8; 65] = desktop_id_sk
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .try_into()
            .unwrap();

        let (st, msg1) = noise_initiator_msg1(&desktop_id_sk, &psk).unwrap();
        assert_eq!(msg1.len(), 81);

        let (mut phone_crypter, msg2) = chromium_phone_respond(&psk, &desktop_id_x962, &msg1);
        assert_eq!(msg2.len(), 81);

        let mut desktop_crypter = noise_initiator_finish(st, &msg2).unwrap();
        assert_eq!(desktop_crypter.write_key, phone_crypter.read_key);
        assert_eq!(desktop_crypter.read_key, phone_crypter.write_key);

        for len in [0usize, 1, 31, 32, 33, 64, 512] {
            let payload: Vec<u8> = (0..len).map(|i| (i & 0xff) as u8).collect();
            let ct = phone_crypter.seal(&payload).unwrap();
            // Padded plaintext multiple of 32 + 16-byte GCM tag.
            assert_eq!((ct.len() - 16) % 32, 0);
            let opened = desktop_crypter.open(&ct).unwrap();
            assert_eq!(opened, payload);

            let ct_back = desktop_crypter.seal(&payload).unwrap();
            let opened_back = phone_crypter.open(&ct_back).unwrap();
            assert_eq!(opened_back, payload);
        }
    }

    #[test]
    fn post_handshake_parses_rev1_and_rev0_and_uv_capability() {
        use ciborium::value::Value;

        let mut get_info = Vec::new();
        ciborium::ser::into_writer(
            &Value::Map(vec![(
                Value::Integer(4.into()),
                Value::Map(vec![
                    (Value::Text("rk".into()), Value::Bool(true)),
                    (Value::Text("uv".into()), Value::Bool(true)),
                ]),
            )]),
            &mut get_info,
        )
        .unwrap();

        let mut rev1 = Vec::new();
        ciborium::ser::into_writer(
            &Value::Map(vec![(Value::Integer(1.into()), Value::Bytes(get_info))]),
            &mut rev1,
        )
        .unwrap();

        let info1 = parse_post_handshake(&rev1).unwrap();
        assert_eq!(info1.protocol_revision, 1);
        assert!(info1.supports_uv);

        // Revision 0: 512-byte padded CBOR with 2-byte LE padding length at the end.
        let mut rev0 = rev1.clone();
        let pad_len = 512 - rev0.len() - 2;
        rev0.resize(510, 0);
        rev0.extend_from_slice(&(pad_len as u16).to_le_bytes());

        let info0 = parse_post_handshake(&rev0).unwrap();
        assert_eq!(info0.protocol_revision, 0);
        assert!(info0.supports_uv);
    }
}
