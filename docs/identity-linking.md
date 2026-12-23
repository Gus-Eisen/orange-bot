# Device identity linking

This prototype imports an existing **dedicated bot identity** rather than inventing a different
AirName. AIR root credentials are sensitive and grant access as that identity. Use only an
explicitly authorized bot account, never an existing human profile.

1. On the destination, create a one-time transport key: `orange-bot link-key`. Only its public
   key is displayed. The private key is kept in the owner-only state directory.
2. On the source Orange client, use the supported `air_live::Air::root_secret()` export API
   after explicit owner approval. A normal Orange client requires the existing account owner
   to approve any linking operation; do not read arbitrary app databases or log secrets.
3. Seal the serialized root credential using AIR's existing authenticated encryption primitive.
   Verify the recipient public key and expected source AirName independently. The following
   illustrates the source-side operation in an authorized integration; it is not an automatic
   device-link or terms-acceptance bypass.

```rust
// Inside an integration using air_live = pinned version, air = 4.0.1,
// and serde_json. The caller must already have obtained owner approval.
let recipient: air::PublicKey = approved_recipient_public_key.parse()?;
let secret = client.root_secret().ok_or("identity is not exportable")?;
assert_eq!(secret.name(), approved_source_airname);
assert!(secret.path().is_empty());
let envelope = recipient.encrypt(serde_json::to_vec(&secret)?);
// Write ONLY envelope to an owner-only file, and transfer over a secure channel.
```

4. On the destination: `orange-bot import <encrypted-envelope> <expected-public-AirName>`.
   The importer verifies the root AirName, refuses replacement, persists the root secret in a
   0600 file, and deletes the one-time transfer key.
5. Remove the encrypted envelope from temporary transfer storage after verifying
   `orange-bot status` returns the expected public AirName. Never send either key, the root
   secret, or device-link codes through chat.

The prototype's transfer primitive complements the source client's authorized export interface.
A future version should implement the ordinary CHK `DeviceLink` QR/session exchange for a fully
self-contained headless pairing flow. The destination's stored root identity must be protected
like the original account; there is no separate per-device revocation in the current protocol.
