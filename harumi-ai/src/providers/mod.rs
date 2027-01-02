#[cfg(feature = "anthropic-no-provider")]
pub mod anthropic;
pub mod echo;
#[cfg(feature = "openai-no-provider")]
pub mod openai;
pub mod segment;

#[cfg(feature = "anthropic-no-provider")]
pub use anthropic::AnthropicTranslator;
pub use echo::EchoTranslator;
#[cfg(feature = "openai-no-provider")]
pub use openai::OpenAiTranslator;
pub use segment::{SegmentAdapter, SegmentTranslator};

/// Default overall timeout for one provider HTTP request.
#[cfg(any(feature = "anthropic-no-provider", feature = "openai-no-provider"))]
pub(crate) const DEFAULT_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// Build the HTTP client shared by the LLM providers.
///
/// Without a timeout a stalled API connection would hang the translation forever.
#[cfg(any(feature = "anthropic-no-provider", feature = "openai-no-provider"))]
pub(crate) fn http_client(timeout: std::time::Duration) -> reqwest::Client {
    // Redirects are refused: reqwest forwards custom headers such as
    // `x-api-key`, and the document text, to whatever host one names.
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(30))
        .timeout(timeout)
        .build()
        // Building only fails if the TLS backend cannot initialise. A default
        // client would follow redirects, so there is nothing to fall back to.
        .expect("cannot initialise the TLS backend")
}
