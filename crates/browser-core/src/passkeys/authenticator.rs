//! A software FIDO2 authenticator: ES256 (P-256) keys, "none" attestation.
//!
//! Builds the byte structures WebAuthn verifiers check: client data, authenticator data,
//! the CBOR attestation object and ECDSA assertion signatures.

use ciborium::Value;
use p256::{
    PublicKey,
    ecdsa::{Signature, SigningKey, signature::Signer as _},
    elliptic_curve::sec1::ToEncodedPoint as _,
    pkcs8::EncodePublicKey as _,
};
use rand_core::{OsRng, RngCore as _};
use sha2::{Digest as _, Sha256};

use super::wire::b64;

/// COSE algorithm identifier for ECDSA with SHA-256 on P-256.
pub const ES256: i64 = -7;

const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;
const FLAG_AT: u8 = 0x40;

/// All-zero AAGUID: no attestation, so verifiers learn nothing about the authenticator.
const AAGUID: [u8; 16] = [0; 16];

pub struct NewKey {
    pub credential_id: Vec<u8>,
    /// The private scalar, 32 bytes.
    pub secret: Vec<u8>,
}

pub fn generate_key() -> NewKey {
    let signing = SigningKey::random(&mut OsRng);
    let mut credential_id = vec![0u8; 32];
    OsRng.fill_bytes(&mut credential_id);
    NewKey {
        credential_id,
        secret: signing.to_bytes().to_vec(),
    }
}

fn signing_key(secret: &[u8]) -> Result<SigningKey, String> {
    SigningKey::from_slice(secret).map_err(|e| format!("stored key is invalid: {e}"))
}

pub fn public_key(secret: &[u8]) -> Result<PublicKey, String> {
    Ok(PublicKey::from(signing_key(secret)?.verifying_key()))
}

/// The public key as a DER SubjectPublicKeyInfo, for `getPublicKey()`.
pub fn public_key_spki(secret: &[u8]) -> Result<Vec<u8>, String> {
    public_key(secret)?
        .to_public_key_der()
        .map(|d| d.as_bytes().to_vec())
        .map_err(|e| e.to_string())
}

/// The public key as a CTAP2-canonical COSE_Key map.
pub fn cose_key(public: &PublicKey) -> Vec<u8> {
    let point = public.to_encoded_point(false);
    let map = Value::Map(vec![
        (Value::Integer(1.into()), Value::Integer(2.into())), // kty: EC2
        (Value::Integer(3.into()), Value::Integer(ES256.into())), // alg: ES256
        (Value::Integer((-1).into()), Value::Integer(1.into())), // crv: P-256
        (
            Value::Integer((-2).into()),
            Value::Bytes(point.x().expect("uncompressed point").to_vec()),
        ),
        (
            Value::Integer((-3).into()),
            Value::Bytes(point.y().expect("uncompressed point").to_vec()),
        ),
    ]);
    cbor(&map)
}

fn cbor(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).expect("writing CBOR to a Vec cannot fail");
    out
}

/// `CollectedClientData`, serialized in the order the spec's limited verification
/// algorithm expects: type, challenge, origin, crossOrigin.
pub fn client_data_json(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
    format!(
        r#"{{"type":{},"challenge":"{}","origin":{},"crossOrigin":false}}"#,
        serde_json::to_string(kind).unwrap(),
        b64(challenge),
        serde_json::to_string(origin).unwrap(),
    )
    .into_bytes()
}

/// Authenticator data. `attested` carries the credential ID and COSE key for registrations.
pub fn authenticator_data(
    rp_id: &str,
    user_verified: bool,
    attested: Option<(&[u8], &[u8])>,
) -> Vec<u8> {
    let mut data =
        Vec::with_capacity(37 + attested.map_or(0, |(id, key)| 18 + id.len() + key.len()));
    data.extend_from_slice(&Sha256::digest(rp_id.as_bytes()));
    let mut flags = FLAG_UP;
    if user_verified {
        flags |= FLAG_UV;
    }
    if attested.is_some() {
        flags |= FLAG_AT;
    }
    data.push(flags);
    // Signature counter: 0 means "this authenticator does not count", as passkey
    // providers that sync or share keys do.
    data.extend_from_slice(&0u32.to_be_bytes());
    if let Some((credential_id, cose_key)) = attested {
        data.extend_from_slice(&AAGUID);
        data.extend_from_slice(&(credential_id.len() as u16).to_be_bytes());
        data.extend_from_slice(credential_id);
        data.extend_from_slice(cose_key);
    }
    data
}

pub fn attestation_object(auth_data: &[u8]) -> Vec<u8> {
    cbor(&Value::Map(vec![
        (Value::Text("fmt".into()), Value::Text("none".into())),
        (Value::Text("attStmt".into()), Value::Map(vec![])),
        (
            Value::Text("authData".into()),
            Value::Bytes(auth_data.to_vec()),
        ),
    ]))
}

/// DER ECDSA signature over `authData || SHA-256(clientDataJSON)`.
pub fn sign_assertion(
    secret: &[u8],
    auth_data: &[u8],
    client_data: &[u8],
) -> Result<Vec<u8>, String> {
    let key = signing_key(secret)?;
    let mut message = auth_data.to_vec();
    message.extend_from_slice(&Sha256::digest(client_data));
    let signature: Signature = key.sign(&message);
    Ok(signature.to_der().as_bytes().to_vec())
}
