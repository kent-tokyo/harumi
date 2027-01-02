#![cfg(feature = "digital-signature")]

/// One-time fixture generation for test RSA keys.
/// Run with: cargo test --test generate_test_fixtures --features digital-signature -- --nocapture
///
/// This generates stable test fixtures that don't change between runs,
/// avoiding non-deterministic key generation.
#[test]
#[ignore]
fn generate_test_rsa_keys() {
    use std::{fs, str::FromStr, time::Duration};

    use der::{Encode, asn1::Ia5String};
    use rsa::pkcs1v15::{Signature, SigningKey};
    use rsa::signature::Keypair;
    use sha2::Sha256;
    use spki::SubjectPublicKeyInfoOwned;
    use x509_cert::builder::{Builder, CertificateBuilder, Profile};
    use x509_cert::ext::pkix::{SubjectAltName, name::GeneralName};
    use x509_cert::{name::Name, serial_number::SerialNumber, time::Validity};

    let cert_path = "tests/fixtures/test_rsa_2048.crt";
    let key_path = "tests/fixtures/test_rsa_2048.der";

    println!("Generating test RSA 2048 key pair...");

    use rand::thread_rng;
    use rsa::{RsaPrivateKey, pkcs8::EncodePrivateKey};

    // Generate RSA 2048 key pair
    let mut rng = thread_rng();
    let bits = 2048;
    let private_key = RsaPrivateKey::new(&mut rng, bits).expect("Failed to generate RSA key pair");

    // Export private key as PKCS#8 DER
    let key_der = private_key
        .to_pkcs8_der()
        .expect("Failed to encode private key")
        .to_bytes()
        .to_vec();

    // Self-signed certificate for the *same* RSA key, so signatures made with
    // `key_der` verify against `cert_der`.
    let name = Name::from_str("CN=harumi test signer").expect("Parse subject name");
    let signer = SigningKey::<Sha256>::new(private_key);
    let public_key =
        SubjectPublicKeyInfoOwned::from_key(signer.verifying_key()).expect("Encode the public key");
    let cert_der = CertificateBuilder::new(
        Profile::Root,
        SerialNumber::from(1u32),
        Validity::from_now(Duration::from_secs(10 * 365 * 24 * 60 * 60)).expect("Set validity"),
        name,
        public_key,
        &signer,
    )
    .and_then(|mut builder| {
        let host = Ia5String::new("test.example.com")?;
        builder.add_extension(&SubjectAltName(vec![GeneralName::DnsName(host)]))?;
        builder.build::<Signature>()
    })
    .expect("Failed to generate cert")
    .to_der()
    .expect("Failed to serialize cert");

    fs::write(cert_path, &cert_der).expect("Failed to write certificate");
    fs::write(key_path, &key_der).expect("Failed to write private key");

    println!("Test RSA fixtures generated successfully.");
}
