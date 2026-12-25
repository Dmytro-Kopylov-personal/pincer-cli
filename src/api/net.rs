use super::{
    is_unsafe_format_char, runtime_config, ApiError, CONFIG_GENERATION, DNS_POOL_QUEUE_CAPACITY,
    DNS_POOL_WORKERS, HTTP_CLIENT, MAX_ARTICLE_HTML_BYTES, MAX_WEB_URL_LEN, UNTRUSTED_HTTP_CLIENT,
    USER_AGENT,
};
use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use serde::de::DeserializeOwned;
use std::fmt;
use std::future::Future;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::Duration;

/// Canonical HTTP(S) URL verified to target a public host (rejecting loopback,
/// private/RFC1918, link-local, metadata, and `.local`/`.internal` hosts).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ValidatedPublicUrl(String);

impl ValidatedPublicUrl {
    pub fn parse(raw: &str) -> Result<Self, ApiError> {
        let Some(canonical) = normalize_web_url(raw) else {
            return Err(ApiError::InvalidUrl(
                "refusing non-HTTP(S) or malformed URL".to_string(),
            ));
        };
        let parsed = url::Url::parse(&canonical)
            .map_err(|err| ApiError::InvalidUrl(format!("invalid URL: {err}")))?;
        match parsed.host() {
            Some(url::Host::Ipv4(ip)) => {
                if !is_public_ip(IpAddr::V4(ip)) {
                    return Err(ApiError::InvalidUrl(
                        "refusing request to non-public IP address".to_string(),
                    ));
                }
            }
            Some(url::Host::Ipv6(ip)) => {
                if !is_public_ip(IpAddr::V6(ip)) {
                    return Err(ApiError::InvalidUrl(
                        "refusing request to non-public IP address".to_string(),
                    ));
                }
            }
            Some(url::Host::Domain(domain)) => {
                if is_forbidden_hostname(domain) {
                    return Err(ApiError::InvalidUrl(
                        "refusing request to local/internal host".to_string(),
                    ));
                }
                if let Ok(ip) = domain.parse::<Ipv6Addr>() {
                    if !is_public_ip(IpAddr::V6(ip)) {
                        return Err(ApiError::InvalidUrl(
                            "refusing request to non-public IP address".to_string(),
                        ));
                    }
                }
            }
            None => {
                return Err(ApiError::InvalidUrl("URL has no host".to_string()));
            }
        }
        Ok(Self(canonical))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

impl AsRef<str> for ValidatedPublicUrl {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ValidatedPublicUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub(super) fn decompress_http_bytes_typed(
    bytes: Vec<u8>,
    content_encoding: Option<&str>,
    auto_detect_gzip: bool,
    max_bytes: usize,
) -> Result<Vec<u8>, ApiError> {
    let enc = content_encoding.unwrap_or("").to_ascii_lowercase();
    let is_gzip = enc.contains("gzip")
        || (auto_detect_gzip && bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b);
    if is_gzip {
        let mut out = Vec::new();
        let read_res = GzDecoder::new(bytes.as_slice())
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out);
        match read_res {
            Ok(_) => {
                if out.len() > max_bytes {
                    return Err(ApiError::PayloadTooLarge(
                        "response is too large after decompression".to_string(),
                    ));
                }
                return Ok(out);
            }
            Err(err) if enc.contains("gzip") => {
                return Err(ApiError::Decompression(format!(
                    "failed to decompress gzip response: {err}"
                )));
            }
            Err(_) => {
                // Magic bytes matched by coincidence without Content-Encoding; keep raw bytes.
                return Ok(bytes);
            }
        }
    }
    if enc.contains("deflate") {
        let mut out = Vec::new();
        let zlib_res = ZlibDecoder::new(bytes.as_slice())
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out);
        match zlib_res {
            Ok(_) => {
                if out.len() > max_bytes {
                    return Err(ApiError::PayloadTooLarge(
                        "response is too large after decompression".to_string(),
                    ));
                }
                return Ok(out);
            }
            Err(err) if !out.is_empty() => {
                // Already decompressed partial zlib output before erroring;
                // don't double-inflate via raw DeflateDecoder.
                return Err(ApiError::Decompression(format!(
                    "failed to decompress deflate response: {err}"
                )));
            }
            Err(_) => {}
        }
        out.clear();
        DeflateDecoder::new(bytes.as_slice())
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut out)
            .map_err(|err| {
                ApiError::Decompression(format!("failed to decompress deflate response: {err}"))
            })?;
        if out.len() > max_bytes {
            return Err(ApiError::PayloadTooLarge(
                "response is too large after decompression".to_string(),
            ));
        }
        return Ok(out);
    }
    Ok(bytes)
}

/// Decompresses `gzip` / `deflate` HTTP payloads with a strict decompressed
/// byte limit to defend against compression bombs. Also handles servers
/// (e.g. pre-compressed S3/CloudFront objects) that serve raw gzip streams.
pub fn decompress_http_bytes(
    bytes: Vec<u8>,
    content_encoding: Option<&str>,
    auto_detect_gzip: bool,
    max_bytes: usize,
) -> anyhow::Result<Vec<u8>> {
    Ok(decompress_http_bytes_typed(
        bytes,
        content_encoding,
        auto_detect_gzip,
        max_bytes,
    )?)
}

pub(super) fn read_response_bytes_typed(
    resp: reqwest::blocking::Response,
    max_bytes: usize,
    auto_detect_gzip: bool,
    too_large_msg: &str,
) -> Result<Vec<u8>, ApiError> {
    let content_encoding = resp
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err(ApiError::PayloadTooLarge(too_large_msg.to_string()));
        }
    }
    let mut bytes = Vec::new();
    resp.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(ApiError::PayloadTooLarge(too_large_msg.to_string()));
    }
    decompress_http_bytes_typed(
        bytes,
        content_encoding.as_deref(),
        auto_detect_gzip,
        max_bytes,
    )
}

/// Shared retry wrapper with exponential backoff for blocking HTTP requests.
/// Non-retryable `ApiError` variants (4xx, bot challenges, SSRF blocks, TLS
/// errors, decompression/size/decode failures) fail fast without sleeping.
pub(super) fn send_with_retry<T, B, H>(build_req: B, handle_resp: H) -> Result<T, ApiError>
where
    B: Fn() -> Result<reqwest::blocking::RequestBuilder, ApiError>,
    H: Fn(reqwest::blocking::Response) -> Result<T, ApiError>,
{
    let cfg = runtime_config();
    let max_attempts = cfg.retry_attempts.max(1);
    let mut last_error: Option<ApiError> = None;

    for attempt in 1..=max_attempts {
        let outcome = build_req()?
            .send()
            .map_err(ApiError::from)
            .and_then(&handle_resp);
        match outcome {
            Ok(val) => return Ok(val),
            Err(err) => {
                if !err.is_retryable() {
                    return Err(err);
                }
                last_error = Some(err);
            }
        }
        if attempt < max_attempts {
            let delay = cfg
                .retry_backoff_ms
                .saturating_mul(2u64.saturating_pow(attempt as u32 - 1))
                .min(5000);
            std::thread::sleep(Duration::from_millis(delay));
        }
    }

    Err(last_error
        .unwrap_or_else(|| ApiError::Other("request failed without error details".to_string())))
}

/// Validates and canonicalizes a web URL (`http` / `https` with a host),
/// rejecting control characters, raw whitespace (which WHATWG `Url::parse`
/// silently strips), and oversized strings before handing it to OS launchers,
/// HTTP clients, or OSC 52 clipboard output.
#[must_use]
pub fn normalize_web_url(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_WEB_URL_LEN {
        return None;
    }
    if raw.chars().any(|ch| {
        ch.is_control()
            || ch.is_whitespace()
            || ('\u{0080}'..='\u{009f}').contains(&ch)
            || is_unsafe_format_char(ch)
    }) {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(parsed.into())
}

/// Whether a URL is safe to hand to the OS browser opener. Provider payloads
/// are untrusted; restricting to canonical HTTP(S) avoids opening local files
/// or custom URI handlers.
#[must_use]
pub fn is_web_url(url: &str) -> bool {
    normalize_web_url(url).is_some()
}

/// Returns true only for globally routable public IP addresses (rejecting
/// loopback, RFC1918 private, link-local/metadata, CGNAT, multicast,
/// unspecified, documentation, benchmarking, NAT64, 6to4, Teredo, ORCHID,
/// IPv4-compatible/translated, and reserved ranges).
#[must_use]
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ipv4(mapped);
            }
            let [seg0, seg1, seg2, ..] = v6.segments();
            // Strictly require IANA Global Unicast (2000::/3). This rejects
            // unspecified (::/128), loopback (::1/128), IPv4-compatible (::/96),
            // IPv4-translated (::ffff:0:0:0/96), NAT64 (64:ff9b::/96,
            // 64:ff9b:1::/48), Discard (100::/64), ULA (fc00::/7), link-local
            // (fe80::/10), site-local (fec0::/10), and multicast (ff00::/8).
            if (seg0 & 0xe000) != 0x2000 {
                return false;
            }
            let is_teredo = seg0 == 0x2001 && seg1 == 0x0000;
            let is_benchmarking = seg0 == 0x2001 && seg1 == 0x0002 && seg2 == 0x0000;
            let is_orchid =
                seg0 == 0x2001 && ((seg1 & 0xfff0) == 0x0010 || (seg1 & 0xfff0) == 0x0020);
            let is_documentation =
                (seg0 == 0x2001 && seg1 == 0x0db8) || (seg0 == 0x3fff && (seg1 & 0xf000) == 0x0000);
            let is_6to4 = seg0 == 0x2002;
            !(is_teredo || is_benchmarking || is_orchid || is_documentation || is_6to4)
        }
    }
}

fn is_public_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    let is_cgnat = a == 100 && (64..=127).contains(&b);
    let is_ietf_protocol = a == 192 && b == 0 && c == 0;
    let is_6to4_relay = a == 192 && b == 88 && c == 99;
    let is_benchmarking = a == 198 && (b == 18 || b == 19);
    let is_this_network = a == 0;
    let is_reserved = a >= 240;
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_multicast()
        || v4.is_unspecified()
        || is_cgnat
        || is_ietf_protocol
        || is_6to4_relay
        || is_benchmarking
        || is_this_network
        || is_reserved)
}

pub(super) fn is_forbidden_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".home.arpa")
        || lower == "ip6-localhost"
        || lower == "ip6-loopback"
}

/// Validates that a URL is a canonical HTTP(S) URL targeting a public host
/// (rejecting loopback, RFC1918 private, link-local, metadata, and `.local`
/// hosts to prevent SSRF).
pub fn validate_public_web_url(raw: &str) -> anyhow::Result<String> {
    Ok(ValidatedPublicUrl::parse(raw)?.into_string())
}

struct PublicOnlyResolver;

struct OffloadDnsState {
    result: Option<Result<Vec<SocketAddr>, std::io::Error>>,
    waker: Option<Waker>,
}

struct DnsJob {
    host: String,
    state: Arc<Mutex<OffloadDnsState>>,
}

/// Fixed-size worker pool for offloaded blocking OS DNS lookups so slow
/// `getaddrinfo` calls neither stall `reqwest`'s Tokio runtime nor spawn
/// unbounded detached OS threads.
fn dns_worker_pool() -> &'static mpsc::SyncSender<DnsJob> {
    static POOL: OnceLock<mpsc::SyncSender<DnsJob>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<DnsJob>(DNS_POOL_QUEUE_CAPACITY);
        let shared_rx = Arc::new(Mutex::new(rx));
        for worker_idx in 0..DNS_POOL_WORKERS {
            let rx_clone = Arc::clone(&shared_rx);
            let _ = thread::Builder::new()
                .name(format!("pincer-dns-{worker_idx}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx_clone
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.recv()
                    };
                    let Ok(job) = job else {
                        break;
                    };
                    // Skip zombie lookups whose `OffloadDnsFuture` was already
                    // dropped on timeout so hung requests don't clog workers.
                    if Arc::strong_count(&job.state) <= 1 {
                        continue;
                    }
                    let res = (job.host.as_str(), 0).to_socket_addrs().and_then(|iter| {
                        let addrs: Vec<SocketAddr> =
                            iter.filter(|sa| is_public_ip(sa.ip())).collect();
                        if addrs.is_empty() {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::PermissionDenied,
                                "refusing connection to non-public IP address",
                            ))
                        } else {
                            Ok(addrs)
                        }
                    });
                    let waker = {
                        let mut guard = job
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.result = Some(res);
                        guard.waker.take()
                    };
                    if let Some(w) = waker {
                        w.wake();
                    }
                });
        }
        tx
    })
}

/// Runs blocking OS DNS resolution on the bounded DNS worker pool so
/// `reqwest::blocking::Client`'s single-threaded Tokio runtime and timeout
/// timers are never stalled by slow `getaddrinfo` calls.
struct OffloadDnsFuture {
    state: Arc<Mutex<OffloadDnsState>>,
}

impl Future for OffloadDnsFuture {
    type Output = Result<reqwest::dns::Addrs, Box<dyn std::error::Error + Send + Sync>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(res) = guard.result.take() {
            return Poll::Ready(match res {
                Ok(addrs) => {
                    let iter: reqwest::dns::Addrs = Box::new(addrs.into_iter());
                    Ok(iter)
                }
                Err(err) => Err(Box::new(err) as Box<dyn std::error::Error + Send + Sync>),
            });
        }
        guard.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl reqwest::dns::Resolve for PublicOnlyResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        if is_forbidden_hostname(&host) {
            return Box::pin(async {
                Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "refusing resolution of local/internal hostname",
                ))
                    as Box<dyn std::error::Error + Send + Sync>)
            });
        }
        let state = Arc::new(Mutex::new(OffloadDnsState {
            result: None,
            waker: None,
        }));
        let job = DnsJob {
            host,
            state: Arc::clone(&state),
        };
        if let Err(err) = dns_worker_pool().try_send(job) {
            let io_err = std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                format!("DNS resolver pool saturated: {err}"),
            );
            let mut guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.result = Some(Err(io_err));
        }
        Box::pin(OffloadDnsFuture { state })
    }
}

pub(super) fn is_non_retryable_request_error(err: &reqwest::Error) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(source) = cur {
        let msg = source.to_string().to_ascii_lowercase();
        if msg.contains("refusing ")
            || msg.contains("too many redirects")
            || msg.contains("dns resolver pool saturated")
            || msg.contains("certificate")
            || msg.contains("invalid peer")
            || msg.contains("unknown issuer")
        {
            return true;
        }
        cur = source.source();
    }
    false
}

pub(super) fn get_json_with_retry<T: DeserializeOwned>(url: &str) -> Result<T, ApiError> {
    let client = http_client()?;
    send_with_retry(
        || {
            Ok(client
                .get(url)
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::ACCEPT_ENCODING, "gzip, deflate"))
        },
        |resp| {
            let status = resp.status();
            if status.is_client_error() {
                return Err(ApiError::HttpStatus {
                    status,
                    message: format!("HTTP {status} for {url}"),
                });
            }
            let ok = resp.error_for_status()?;
            let bytes = read_response_bytes_typed(
                ok,
                MAX_ARTICLE_HTML_BYTES,
                true,
                "JSON response is too large",
            )?;
            serde_json::from_slice::<T>(&bytes)
                .map_err(|err| ApiError::Decode(format!("invalid JSON payload: {err}")))
        },
    )
}

fn build_http_client(no_proxy: bool) -> Result<reqwest::blocking::Client, ApiError> {
    let trusted_api_only = !no_proxy;
    let redirect_policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        let target = attempt.url();
        if let Some(prev) = attempt.previous().last() {
            if prev.scheme() == "https" && target.scheme() == "http" {
                return attempt.error("refusing HTTPS-to-HTTP redirect downgrade");
            }
            if trusted_api_only && prev.host_str() != target.host_str() {
                return attempt.error("refusing cross-host redirect on API client");
            }
        }
        if let Err(err) = ValidatedPublicUrl::parse(target.as_str()) {
            return attempt.error(err);
        }
        attempt.follow()
    });

    let cfg = runtime_config();
    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .referer(false)
        .redirect(redirect_policy)
        .dns_resolver(Arc::new(PublicOnlyResolver))
        .connect_timeout(Duration::from_millis(cfg.connect_timeout_ms))
        .timeout(Duration::from_millis(cfg.request_timeout_ms));
    if no_proxy {
        // Untrusted article/image/RSS fetches must bypass system proxy env vars
        // so HTTP_PROXY/HTTPS_PROXY cannot tunnel around `PublicOnlyResolver`.
        builder = builder.no_proxy();
    }
    Ok(builder.build()?)
}

fn get_or_init_http_client(
    slot: &Mutex<Option<(u64, reqwest::blocking::Client)>>,
    no_proxy: bool,
) -> Result<reqwest::blocking::Client, ApiError> {
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let gen = CONFIG_GENERATION.load(Ordering::SeqCst);
    if let Some((cached_gen, ref client)) = *guard {
        if cached_gen == gen {
            return Ok(client.clone());
        }
    }
    let client = build_http_client(no_proxy)?;
    if CONFIG_GENERATION.load(Ordering::SeqCst) == gen {
        *guard = Some((gen, client.clone()));
    }
    Ok(client)
}

pub(super) fn http_client() -> Result<reqwest::blocking::Client, ApiError> {
    get_or_init_http_client(&HTTP_CLIENT, false)
}

pub(super) fn untrusted_http_client() -> Result<reqwest::blocking::Client, ApiError> {
    get_or_init_http_client(&UNTRUSTED_HTTP_CLIENT, true)
}
