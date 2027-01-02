#[cfg(feature = "anthropic")]
pub mod anthropic;
pub mod echo;
#[cfg(feature = "openai")]
pub mod openai;
pub mod segment;

#[cfg(feature = "anthropic")]
pub use anthropic::AnthropicTranslator;
pub use echo::EchoTranslator;
#[cfg(feature = "openai")]
pub use openai::OpenAiTranslator;
pub use segment::{SegmentAdapter, SegmentTranslator};

/// Default overall timeout for one provider HTTP request.
#[cfg(any(feature = "anthropic", feature = "openai"))]
pub(crate) const DEFAULT_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// Build the HTTP client shared by the LLM providers.
///
/// Without a timeout a stalled API connection would hang the translation forever.
#[cfg(any(feature = "anthropic", feature = "openai"))]
pub(crate) fn http_client(timeout: std::time::Duration) -> reqwest::Client {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let tls = tls_config(roots).expect("cannot initialise the TLS backend");
    // Redirects are refused: reqwest forwards custom headers such as
    // `x-api-key`, and the document text, to whatever host one names.
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(30))
        .timeout(timeout)
        .use_preconfigured_tls(tls)
        .build()
        // Building only fails if the TLS backend cannot initialise. A default
        // client would follow redirects, so there is nothing to fall back to.
        .expect("cannot initialise the TLS backend")
}

/// TLS settings using the application's rustls `CryptoProvider` if it installed
/// one, and the pure-Rust RustCrypto provider otherwise.
#[cfg(any(feature = "anthropic", feature = "openai"))]
fn tls_config(roots: rustls::RootCertStore) -> Result<rustls::ClientConfig, rustls::Error> {
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(rustls_rustcrypto::provider()));
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

#[cfg(all(test, any(feature = "anthropic", feature = "openai")))]
mod tests {
    use std::sync::Arc;

    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
    use rustls::{ClientConnection, RootCertStore, ServerConfig, ServerConnection};

    use super::*;

    const CERT: &[u8] = include_bytes!("../../tests/fixtures/tls_test_cert.der");
    const KEY: &[u8] = include_bytes!("../../tests/fixtures/tls_test_key.der");

    fn handshake(roots: RootCertStore) -> Result<(), rustls::Error> {
        let key = PrivateKeyDer::Pkcs8(KEY.to_vec().into());
        let server = ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(CERT)], key)?;
        let name = ServerName::try_from("test.example.com").unwrap();
        let mut client = ClientConnection::new(Arc::new(tls_config(roots)?), name)?;
        let mut server = ServerConnection::new(Arc::new(server))?;
        while client.is_handshaking() || server.is_handshaking() {
            let mut wire = Vec::new();
            client.write_tls(&mut wire).unwrap();
            server.read_tls(&mut &wire[..]).unwrap();
            server.process_new_packets()?;
            wire.clear();
            server.write_tls(&mut wire).unwrap();
            client.read_tls(&mut &wire[..]).unwrap();
            client.process_new_packets()?;
        }
        Ok(())
    }

    #[test]
    fn handshake_needs_a_trusted_certificate() {
        let mut trusted = RootCertStore::empty();
        trusted.add(CertificateDer::from(CERT)).unwrap();
        handshake(trusted).unwrap();
        assert!(matches!(
            handshake(RootCertStore::empty()),
            Err(rustls::Error::InvalidCertificate(_))
        ));
    }

    #[test]
    fn http_client_builds_without_an_installed_provider() {
        http_client(DEFAULT_REQUEST_TIMEOUT);
    }
}
