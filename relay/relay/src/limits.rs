//! Rate limits by client address: a token bucket each, for sign-in and
//! connection attempts. Webhooks aren't limited here; their signature check
//! is cheap and comes first.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

use axum::http::HeaderMap;
use parking_lot::Mutex;

/// One bucket per address.
pub struct Limiter {
    buckets: Mutex<HashMap<IpAddr, (f64, Instant)>>,
    per_second: f64,
    burst: f64,
}

impl Limiter {
    /// Allows `burst` at once, refilling `per_minute` a minute.
    pub fn new(per_minute: f64, burst: f64) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            per_second: per_minute / 60.0,
            burst,
        }
    }

    /// Takes one from `address`'s bucket: `false` when it is empty.
    pub fn allow(&self, address: IpAddr) -> bool {
        let now = Instant::now();
        let mut buckets = self.buckets.lock();
        if buckets.len() > 50_000 {
            let (per_second, burst) = (self.per_second, self.burst);
            buckets.retain(|_, (tokens, at)| {
                *tokens + now.duration_since(*at).as_secs_f64() * per_second < burst
            });
        }
        let (tokens, at) = buckets.entry(address).or_insert((self.burst, now));
        *tokens =
            (*tokens + now.duration_since(*at).as_secs_f64() * self.per_second).min(self.burst);
        *at = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// The client's address: the peer, or with `trust_proxy` the first
/// `X-Forwarded-For` entry the proxy put there.
pub fn client_address(peer: SocketAddr, headers: &HeaderMap, trust_proxy: bool) -> IpAddr {
    if trust_proxy
        && let Some(forwarded) = headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .and_then(|value| value.trim().parse().ok())
    {
        return forwarded;
    }
    peer.ip()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use std::time::Duration;

    fn address(text: &str) -> IpAddr {
        text.parse().expect("address")
    }

    #[test]
    fn a_bucket_allows_its_burst_then_empties() {
        let limiter = Limiter::new(0.0, 2.0);
        let client = address("203.0.113.5");
        assert!(limiter.allow(client));
        assert!(limiter.allow(client));
        assert!(!limiter.allow(client));
    }

    #[test]
    fn buckets_are_per_address() {
        let limiter = Limiter::new(0.0, 1.0);
        assert!(limiter.allow(address("203.0.113.5")));
        assert!(!limiter.allow(address("203.0.113.5")));
        assert!(limiter.allow(address("203.0.113.6")));
    }

    #[test]
    fn a_bucket_refills_over_time() {
        // 6000 a minute is 100 a second: a few milliseconds refill a token.
        let limiter = Limiter::new(6_000.0, 1.0);
        let client = address("203.0.113.7");
        assert!(limiter.allow(client));
        assert!(!limiter.allow(client));
        std::thread::sleep(Duration::from_millis(30));
        assert!(limiter.allow(client));
    }

    #[test]
    fn the_peer_is_used_without_a_trusted_proxy() {
        let peer: SocketAddr = "198.51.100.2:4000".parse().expect("peer");
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.9, 10.0.0.1"),
        );
        assert_eq!(
            client_address(peer, &headers, false),
            address("198.51.100.2")
        );
    }

    #[test]
    fn a_trusted_proxy_supplies_the_first_forwarded_address() {
        let peer: SocketAddr = "198.51.100.2:4000".parse().expect("peer");
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static(" 203.0.113.9 , 10.0.0.1"),
        );
        assert_eq!(client_address(peer, &headers, true), address("203.0.113.9"));
    }

    #[test]
    fn an_unusable_forwarded_header_falls_back_to_the_peer() {
        let peer: SocketAddr = "198.51.100.2:4000".parse().expect("peer");
        for value in ["not-an-address", "", "10.0.0.1"] {
            let mut headers = HeaderMap::new();
            headers.insert(
                "x-forwarded-for",
                HeaderValue::from_str(value).expect("header"),
            );
            let expected = if value == "10.0.0.1" {
                address("10.0.0.1")
            } else {
                address("198.51.100.2")
            };
            assert_eq!(client_address(peer, &headers, true), expected, "{value}");
        }
        assert_eq!(
            client_address(peer, &HeaderMap::new(), true),
            address("198.51.100.2")
        );
    }
}
