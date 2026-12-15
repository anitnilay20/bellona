// WebAuthn bridge: routes navigator.credentials.create/get({ publicKey }) to GPUI
// Browser's built-in passkey authenticator. Injected into the main frame only, with a
// per-webview TOKEN that cross-origin frames never see; the native side also checks
// that the posting frame shares the page's origin.
(function (TOKEN) {
  'use strict';
  if (window.__gpuiPasskeys || !window.ipc) return;
  const ipc = window.ipc;
  const post = (o) => ipc.postMessage(JSON.stringify(o));
  const pending = new Map();
  let nextId = 1;

  const bytesOf = (src) => {
    if (src instanceof ArrayBuffer) return new Uint8Array(src);
    if (ArrayBuffer.isView(src)) return new Uint8Array(src.buffer, src.byteOffset, src.byteLength);
    throw new TypeError('Expected an ArrayBuffer or ArrayBufferView');
  };
  const toB64 = (src) => {
    const bytes = bytesOf(src);
    let s = '';
    for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]);
    return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  };
  const fromB64 = (str) => {
    const s = String(str).replace(/-/g, '+').replace(/_/g, '/');
    const bin = atob(s + '='.repeat((4 - (s.length % 4)) % 4));
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out.buffer;
  };
  const descriptors = (list) => Array.from(list || [], (d) => ({
    type: d.type || 'public-key', id: toB64(d.id), transports: d.transports,
  }));

  const encodeCreate = (pk) => ({
    rp: { id: pk.rp && pk.rp.id, name: (pk.rp && pk.rp.name) || '' },
    user: { id: toB64(pk.user.id), name: pk.user.name || '', displayName: pk.user.displayName || '' },
    challenge: toB64(pk.challenge),
    pubKeyCredParams: Array.from(pk.pubKeyCredParams || [], (p) => ({ type: p.type, alg: p.alg })),
    timeout: pk.timeout,
    excludeCredentials: descriptors(pk.excludeCredentials),
    authenticatorSelection: pk.authenticatorSelection || {},
    attestation: pk.attestation || 'none',
    extensions: { credProps: !!(pk.extensions && pk.extensions.credProps) },
  });
  const encodeGet = (pk) => ({
    challenge: toB64(pk.challenge),
    rpId: pk.rpId,
    timeout: pk.timeout,
    allowCredentials: descriptors(pk.allowCredentials),
    userVerification: pk.userVerification || 'preferred',
  });

  const PKC = window.PublicKeyCredential;
  const AttResp = window.AuthenticatorAttestationResponse;
  const AsrResp = window.AuthenticatorAssertionResponse;
  // Own properties shadow the native prototype's getters, so `instanceof` still works.
  const make = (proto, props) => {
    const o = Object.create(proto || Object.prototype);
    for (const k of Object.keys(props)) Object.defineProperty(o, k, { value: props[k], enumerable: true });
    return o;
  };
  const clone = (v) => JSON.parse(JSON.stringify(v));

  function buildCredential(json) {
    const r = json.response;
    const response = r.attestationObject
      ? make(AttResp && AttResp.prototype, {
          clientDataJSON: fromB64(r.clientDataJSON),
          attestationObject: fromB64(r.attestationObject),
          getTransports: () => r.transports.slice(),
          getAuthenticatorData: () => fromB64(r.authenticatorData),
          getPublicKey: () => fromB64(r.publicKey),
          getPublicKeyAlgorithm: () => r.publicKeyAlgorithm,
        })
      : make(AsrResp && AsrResp.prototype, {
          clientDataJSON: fromB64(r.clientDataJSON),
          authenticatorData: fromB64(r.authenticatorData),
          signature: fromB64(r.signature),
          userHandle: r.userHandle ? fromB64(r.userHandle) : null,
        });
    const asJson = clone(json);
    return make(PKC && PKC.prototype, {
      id: json.id,
      rawId: fromB64(json.rawId),
      type: 'public-key',
      response,
      authenticatorAttachment: json.authenticatorAttachment,
      getClientExtensionResults: () => clone(json.clientExtensionResults || {}),
      toJSON: () => clone(asJson),
    });
  }

  function request(op, options, signal) {
    return new Promise((resolve, reject) => {
      const abortError = () => (signal && signal.reason) || new DOMException('The operation was aborted.', 'AbortError');
      if (signal && signal.aborted) return reject(abortError());
      const id = nextId++;
      pending.set(id, { resolve, reject });
      if (signal) {
        signal.addEventListener('abort', () => {
          if (pending.delete(id)) {
            post({ t: 'webauthn-cancel', token: TOKEN, id });
            reject(abortError());
          }
        }, { once: true });
      }
      post({ t: 'webauthn', token: TOKEN, id, op, origin: location.origin, options });
    });
  }

  function settle(id, ok, err) {
    const p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    if (err) {
      p.reject(err.name === 'TypeError' ? new TypeError(err.message) : new DOMException(err.message, err.name));
    } else {
      try { p.resolve(buildCredential(ok)); } catch (e) { p.reject(e); }
    }
  }
  Object.defineProperty(window, '__gpuiPasskeys', { value: Object.freeze({ settle }) });

  const container = navigator.credentials;
  const origCreate = container && container.create ? container.create.bind(container) : null;
  const origGet = container && container.get ? container.get.bind(container) : null;
  const unsupported = () => Promise.reject(new DOMException('Not supported', 'NotSupportedError'));

  function create(options) {
    if (!options || !options.publicKey) return origCreate ? origCreate(options) : unsupported();
    let encoded;
    try { encoded = encodeCreate(options.publicKey); } catch (e) { return Promise.reject(new TypeError(e.message)); }
    return request('create', encoded, options.signal);
  }

  function get(options) {
    if (!options || !options.publicKey) return origGet ? origGet(options) : unsupported();
    if (options.mediation === 'conditional') {
      // No autofill UI: a conditional request waits until it is aborted, like a browser
      // whose user never picks a suggestion.
      return new Promise((_, reject) => {
        const s = options.signal;
        if (s) s.addEventListener('abort', () => reject(s.reason || new DOMException('Aborted', 'AbortError')), { once: true });
      });
    }
    let encoded;
    try { encoded = encodeGet(options.publicKey); } catch (e) { return Promise.reject(new TypeError(e.message)); }
    return request('get', encoded, options.signal);
  }

  if (container) {
    Object.defineProperty(container, 'create', { value: create, configurable: true });
    Object.defineProperty(container, 'get', { value: get, configurable: true });
  } else {
    Object.defineProperty(navigator, 'credentials', {
      value: { create, get, store: unsupported, preventSilentAccess: () => Promise.resolve() },
      configurable: true,
    });
  }

  const Klass = PKC || function PublicKeyCredential() { throw new TypeError('Illegal constructor'); };
  const def = (k, v) => { try { Object.defineProperty(Klass, k, { value: v, configurable: true, writable: true }); } catch (_) {} };
  def('isUserVerifyingPlatformAuthenticatorAvailable', () => Promise.resolve(true));
  def('isConditionalMediationAvailable', () => Promise.resolve(false));
  def('getClientCapabilities', () => Promise.resolve({
    conditionalCreate: false, conditionalGet: false, hybridTransport: false,
    passkeyPlatformAuthenticator: true, userVerifyingPlatformAuthenticator: true,
    relatedOrigins: false, signalAllAcceptedCredentials: false,
    signalCurrentUserDetails: false, signalUnknownCredential: false,
  }));
  if (!Klass.parseCreationOptionsFromJSON) {
    def('parseCreationOptionsFromJSON', (j) => Object.assign({}, j, {
      challenge: fromB64(j.challenge),
      user: Object.assign({}, j.user, { id: fromB64(j.user.id) }),
      excludeCredentials: (j.excludeCredentials || []).map((d) => Object.assign({}, d, { id: fromB64(d.id) })),
    }));
  }
  if (!Klass.parseRequestOptionsFromJSON) {
    def('parseRequestOptionsFromJSON', (j) => Object.assign({}, j, {
      challenge: fromB64(j.challenge),
      allowCredentials: (j.allowCredentials || []).map((d) => Object.assign({}, d, { id: fromB64(d.id) })),
    }));
  }
  if (!PKC) Object.defineProperty(window, 'PublicKeyCredential', { value: Klass, configurable: true, writable: true });
})
