//! End-to-end checks that verify our output the way a relying party's server would.

use ciborium::Value;
use p256::{
    EncodedPoint,
    ecdsa::{Signature, VerifyingKey, signature::Verifier as _},
    pkcs8::DecodePublicKey as _,
};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::{store::MemoryStore, wire::*, *};

const PAGE: &str = "https://login.example.com/signin";
const CHALLENGE: &[u8] = b"0123456789abcdef-challenge";

fn service() -> PasskeyService {
    PasskeyService::new(Box::new(MemoryStore::default()))
}

fn creation(rp_id: Option<&str>, user_id: &[u8]) -> CreationOptions {
    serde_json::from_value(json!({
        "rp": { "id": rp_id, "name": "Example" },
        "user": { "id": b64(user_id), "name": "alice@example.com", "displayName": "Alice" },
        "challenge": b64(CHALLENGE),
        "pubKeyCredParams": [{ "type": "public-key", "alg": -8 }, { "type": "public-key", "alg": -7 }],
        "authenticatorSelection": { "residentKey": "required", "userVerification": "preferred" },
        "extensions": { "credProps": true }
    }))
    .unwrap()
}

fn request(rp_id: Option<&str>, allow: &[&[u8]]) -> RequestOptions {
    serde_json::from_value(json!({
        "challenge": b64(CHALLENGE),
        "rpId": rp_id,
        "allowCredentials": allow.iter().map(|id| json!({ "type": "public-key", "id": b64(id) })).collect::<Vec<_>>(),
        "userVerification": "required"
    }))
    .unwrap()
}

fn json_of(cred: &PublicKeyCredentialJson) -> serde_json::Value {
    serde_json::to_value(cred).unwrap()
}

fn field(v: &serde_json::Value, path: &str) -> Vec<u8> {
    let s = v
        .pointer(path)
        .and_then(|s| s.as_str())
        .unwrap_or_else(|| panic!("missing {path}"));
    unb64(s).unwrap()
}

fn map_get<'a>(map: &'a Value, key: &Value) -> &'a Value {
    map.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .unwrap()
}

/// Verifies a registration as a relying party would; returns (credential id, public key).
fn verify_registration(
    cred: &serde_json::Value,
    rp_id: &str,
    origin: &str,
) -> (Vec<u8>, VerifyingKey) {
    let client_data: serde_json::Value =
        serde_json::from_slice(&field(cred, "/response/clientDataJSON")).unwrap();
    assert_eq!(client_data["type"], "webauthn.create");
    assert_eq!(client_data["challenge"], b64(CHALLENGE));
    assert_eq!(client_data["origin"], origin);
    assert_eq!(client_data["crossOrigin"], false);

    let att: Value =
        ciborium::from_reader(&field(cred, "/response/attestationObject")[..]).unwrap();
    assert_eq!(
        map_get(&att, &Value::Text("fmt".into())),
        &Value::Text("none".into())
    );
    let auth_data = map_get(&att, &Value::Text("authData".into()))
        .as_bytes()
        .unwrap()
        .clone();
    assert_eq!(auth_data, field(cred, "/response/authenticatorData"));

    assert_eq!(
        &auth_data[..32],
        Sha256::digest(rp_id.as_bytes()).as_slice()
    );
    let flags = auth_data[32];
    assert_eq!(flags & 0x01, 0x01, "user present");
    assert_eq!(flags & 0x40, 0x40, "attested credential data");
    let id_len = u16::from_be_bytes([auth_data[53], auth_data[54]]) as usize;
    let credential_id = auth_data[55..55 + id_len].to_vec();
    assert_eq!(credential_id, field(cred, "/rawId"));

    let cose: Value = ciborium::from_reader(&auth_data[55 + id_len..]).unwrap();
    let int = |i: i64| Value::Integer(i.into());
    assert_eq!(map_get(&cose, &int(3)), &int(-7));
    let x = map_get(&cose, &int(-2)).as_bytes().unwrap();
    let y = map_get(&cose, &int(-3)).as_bytes().unwrap();
    let point = EncodedPoint::from_affine_coordinates(x[..].into(), y[..].into(), false);
    let key = VerifyingKey::from_encoded_point(&point).unwrap();

    // getPublicKey() must describe the same key.
    let spki = VerifyingKey::from_public_key_der(&field(cred, "/response/publicKey")).unwrap();
    assert_eq!(spki, key);
    (credential_id, key)
}

fn verify_assertion(cred: &serde_json::Value, rp_id: &str, origin: &str, key: &VerifyingKey) -> u8 {
    let client_data_bytes = field(cred, "/response/clientDataJSON");
    let client_data: serde_json::Value = serde_json::from_slice(&client_data_bytes).unwrap();
    assert_eq!(client_data["type"], "webauthn.get");
    assert_eq!(client_data["origin"], origin);
    let auth_data = field(cred, "/response/authenticatorData");
    assert_eq!(
        &auth_data[..32],
        Sha256::digest(rp_id.as_bytes()).as_slice()
    );
    assert_eq!(auth_data.len(), 37, "no attested data in assertions");

    let mut signed = auth_data.clone();
    signed.extend_from_slice(&Sha256::digest(&client_data_bytes));
    let signature = Signature::from_der(&field(cred, "/response/signature")).unwrap();
    key.verify(&signed, &signature)
        .expect("assertion signature verifies");
    auth_data[32]
}

#[test]
fn register_then_sign_in() {
    let mut svc = service();
    let ceremony = svc
        .begin_create(PAGE, &creation(Some("example.com"), b"user-1"))
        .unwrap();
    assert_eq!(ceremony.rp_id, "example.com");
    assert_eq!(ceremony.origin, "https://login.example.com");
    assert!(!ceremony.replaces_existing);

    let reg = json_of(&svc.finish_create(ceremony, false).unwrap());
    assert_eq!(reg["clientExtensionResults"]["credProps"]["rk"], true);
    assert_eq!(reg["type"], "public-key");
    let (credential_id, key) =
        verify_registration(&reg, "example.com", "https://login.example.com");

    // A sibling subdomain of the same site can sign in with an RP ID of example.com.
    let get = svc
        .begin_get(
            "https://www.example.com/",
            &request(Some("example.com"), &[]),
        )
        .unwrap();
    assert_eq!(get.candidates.len(), 1);
    assert_eq!(
        get.candidates[0].account_label(),
        "Alice (alice@example.com)"
    );
    let assertion = json_of(&svc.finish_get(get, &credential_id, true).unwrap());
    let flags = verify_assertion(&assertion, "example.com", "https://www.example.com", &key);
    assert_eq!(flags & 0x05, 0x05, "user present and verified");
    assert_eq!(field(&assertion, "/response/userHandle"), b"user-1");
    assert!(svc.list().unwrap()[0].last_used_at.is_some());
}

#[test]
fn other_sites_cannot_see_or_use_passkeys() {
    let mut svc = service();
    let c = svc
        .begin_create(PAGE, &creation(Some("example.com"), b"u"))
        .unwrap();
    let reg = json_of(&svc.finish_create(c, true).unwrap());
    let id = field(&reg, "/rawId");

    // Different site: no candidates, and claiming the RP ID is a SecurityError.
    let get = svc
        .begin_get("https://evil.test/", &request(None, &[]))
        .unwrap();
    assert!(get.candidates.is_empty());
    assert!(svc.finish_get(get, &id, true).is_err());
    let err = svc
        .begin_get("https://evil.test/", &request(Some("example.com"), &[]))
        .unwrap_err();
    assert_eq!(err.name, "SecurityError");

    // Insecure page.
    let err = svc
        .begin_get("http://example.com/", &request(None, &[]))
        .unwrap_err();
    assert_eq!(err.name, "SecurityError");
}

#[test]
fn user_verification_required_is_enforced() {
    let mut svc = service();
    let mut opts = creation(None, b"u");
    opts.authenticator_selection.user_verification = Some("required".into());
    let c = svc.begin_create(PAGE, &opts).unwrap();
    assert!(c.user_verification_required);
    assert_eq!(
        svc.finish_create(c, false).unwrap_err().name,
        "NotAllowedError"
    );
    assert!(svc.list().unwrap().is_empty());
}

#[test]
fn exclude_list_and_replacement() {
    let mut svc = service();
    let c = svc
        .begin_create(PAGE, &creation(None, b"same-user"))
        .unwrap();
    let first = field(&json_of(&svc.finish_create(c, true).unwrap()), "/rawId");

    let mut opts = creation(None, b"same-user");
    opts.exclude_credentials = vec![CredentialDescriptor {
        kind: "public-key".into(),
        id: b64(&first),
    }];
    assert_eq!(
        svc.begin_create(PAGE, &opts).unwrap_err().name,
        "InvalidStateError"
    );

    // Without the exclude list, the account's passkey is replaced, not duplicated.
    let c = svc
        .begin_create(PAGE, &creation(None, b"same-user"))
        .unwrap();
    assert!(c.replaces_existing);
    let second = field(&json_of(&svc.finish_create(c, true).unwrap()), "/rawId");
    let list = svc.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].credential_id, second);

    // allowCredentials filters candidates.
    let get = svc.begin_get(PAGE, &request(None, &[&first])).unwrap();
    assert!(get.candidates.is_empty());
    svc.delete(&second).unwrap();
    assert!(svc.list().unwrap().is_empty());
}

#[test]
fn rejects_bad_options() {
    let mut svc = service();
    let mut opts = creation(None, b"u");
    opts.pub_key_cred_params = vec![CredentialParameter {
        kind: "public-key".into(),
        alg: -257,
    }];
    assert_eq!(
        svc.begin_create(PAGE, &opts).unwrap_err().name,
        "NotSupportedError"
    );

    let mut opts = creation(None, &[0u8; 65]);
    assert_eq!(svc.begin_create(PAGE, &opts).unwrap_err().name, "TypeError");
    opts = creation(None, b"u");
    opts.challenge = "!!!".into();
    assert_eq!(svc.begin_create(PAGE, &opts).unwrap_err().name, "TypeError");
}
