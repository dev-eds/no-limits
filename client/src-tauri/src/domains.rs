//! Domain rules copied from nanoDNS (`drakmor/nanoDNS`, main.c).
//!
//! The original payload resolves these masks to `0.0.0.0`. The desktop client
//! resolves them to localhost instead, where the hub's HTTP server listens.

/// Override masks from nanoDNS's default `[overrides]` section.
pub const OVERRIDE_MASKS: [&str; 8] = [
    "*.playstation.com",
    "*.playstation.com.*",
    "playstation.com",
    "*.playstation.net",
    "*.playstation.net.*",
    "*.psndl.net",
    "playstation.net",
    "psndl.net",
];

/// Exceptions from nanoDNS's default `[exceptions]` section. These bypass the
/// local overrides and are forwarded upstream untouched.
pub const EXCEPTIONS: [&str; 6] = [
    "feature.api.playstation.com",
    "*.stun.playstation.net",
    "stun.*.playstation.net",
    "ena.net.playstation.net",
    "post.net.playstation.net",
    "gst.prod.dl.playstation.net",
];

/// Upstream resolvers from nanoDNS's default configuration.
pub const DEFAULT_UPSTREAMS: [&str; 3] = ["1.1.1.1", "8.8.8.8", "77.88.8.8"];

/// Lowercase a DNS name and drop the trailing root dot, mirroring
/// `normalize_domain()` in nanoDNS.
pub fn normalize_domain(input: &str) -> String {
    let mut out: String = input
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .collect::<String>()
        .trim_end_matches('.')
        .to_string();
    out.make_ascii_lowercase();
    out
}

/// Shell-style mask matching, ported from nanoDNS's `domain_mask_match()`.
///
/// Supported syntax: `*` (any run), `?` (one byte), `[abc]` / `[a-z]` /
/// `[!abc]` character classes and `\` escapes.
pub fn mask_match(mask: &str, domain: &str) -> bool {
    mask_match_bytes(mask.as_bytes(), domain.as_bytes())
}

fn mask_match_bytes(mask: &[u8], domain: &[u8]) -> bool {
    let mut mi = 0usize;
    let mut di = 0usize;

    while mi < mask.len() {
        match mask[mi] {
            b'*' => {
                while mi < mask.len() && mask[mi] == b'*' {
                    mi += 1;
                }

                if mi == mask.len() {
                    return true;
                }

                while di <= domain.len() {
                    if mask_match_bytes(&mask[mi..], &domain[di..]) {
                        return true;
                    }
                    if di == domain.len() {
                        break;
                    }
                    di += 1;
                }

                return false;
            }
            b'?' => {
                if di >= domain.len() {
                    return false;
                }
                mi += 1;
                di += 1;
            }
            b'[' => {
                let negate = matches!(mask.get(mi + 1), Some(b'!') | Some(b'^'));
                let mut p = mi + 1 + usize::from(negate);
                let mut matched = false;

                // A `]` immediately after the opening bracket is a literal.
                if mask.get(p) == Some(&b']') {
                    matched = domain.get(di) == Some(&b']');
                    p += 1;
                }

                while p < mask.len() && mask[p] != b']' {
                    let (start, next) = if mask[p] == b'\\' && p + 1 < mask.len() {
                        (mask[p + 1], p + 2)
                    } else {
                        (mask[p], p + 1)
                    };
                    p = next;

                    let mut end = start;
                    if mask.get(p) == Some(&b'-')
                        && mask.get(p + 1).is_some()
                        && mask.get(p + 1) != Some(&b']')
                    {
                        p += 1;
                        if mask[p] == b'\\' && p + 1 < mask.len() {
                            end = mask[p + 1];
                            p += 2;
                        } else {
                            end = mask[p];
                            p += 1;
                        }
                    }

                    if let Some(&c) = domain.get(di) {
                        if c >= start && c <= end {
                            matched = true;
                        }
                    }
                }

                if p >= mask.len() || mask[p] != b']' {
                    // Unterminated class: treat `[` as a literal byte.
                    if mask[mi] != *domain.get(di).unwrap_or(&0) {
                        return false;
                    }
                    mi += 1;
                    di += 1;
                    continue;
                }

                if negate {
                    if matched {
                        return false;
                    }
                } else if !matched {
                    return false;
                }

                mi = p + 1;
                if di >= domain.len() {
                    return false;
                }
                di += 1;
            }
            b'\\' if mi + 1 < mask.len() => {
                mi += 1;
                if domain.get(di) != Some(&mask[mi]) {
                    return false;
                }
                mi += 1;
                di += 1;
            }
            literal => {
                if domain.get(di) != Some(&literal) {
                    return false;
                }
                mi += 1;
                di += 1;
            }
        }
    }

    di == domain.len()
}

/// Returns the first override mask that matches `domain`, if any.
pub fn matching_rule(domain: &str) -> Option<&'static str> {
    let domain = normalize_domain(domain);
    OVERRIDE_MASKS
        .iter()
        .copied()
        .find(|mask| mask_match(mask, &domain))
}

/// Returns the first exception mask that matches `domain`, if any.
pub fn matching_exception(domain: &str) -> Option<&'static str> {
    let domain = normalize_domain(domain);
    EXCEPTIONS
        .iter()
        .copied()
        .find(|mask| mask_match(mask, &domain))
}

/// Resolves `domain` the same way the DNS server does, without sending a
/// packet. Used by the UI's "test a domain" helper.
pub fn resolve(domain: &str) -> Resolution {
    let normalized = normalize_domain(domain);
    if let Some(mask) = matching_exception(&normalized) {
        return Resolution {
            domain: normalized,
            action: "exception",
            rule: Some(mask),
        };
    }
    if let Some(mask) = matching_rule(&normalized) {
        return Resolution {
            domain: normalized,
            action: "redirect",
            rule: Some(mask),
        };
    }
    Resolution {
        domain: normalized,
        action: "forward",
        rule: None,
    }
}

#[derive(Debug, Clone)]
pub struct Resolution {
    pub domain: String,
    pub action: &'static str,
    pub rule: Option<&'static str>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_wildcard_overrides() {
        assert!(matching_rule("playstation.com").is_some());
        assert!(matching_rule("www.playstation.com").is_some());
        assert!(matching_rule("a.b.playstation.com").is_some());
        assert!(matching_rule("PLAYSTATION.NET.").is_some());
        assert!(matching_rule("store.playstation.net").is_some());
        assert!(matching_rule("psndl.net").is_some());
        assert!(matching_rule("example.com").is_none());
        assert!(matching_rule("notplaystation.com").is_none());
    }

    #[test]
    fn exceptions_win() {
        assert!(matching_exception("feature.api.playstation.com").is_some());
        assert!(matching_exception("a.stun.playstation.net").is_some());
        assert!(matching_exception("stun.a.playstation.net").is_some());
        assert!(matching_exception("ena.net.playstation.net").is_some());
        assert!(matching_exception("post.net.playstation.net").is_some());
        assert!(matching_exception("gst.prod.dl.playstation.net").is_some());
        assert!(matching_exception("www.playstation.com").is_none());
    }

    #[test]
    fn mask_syntax() {
        assert!(mask_match("api??.test.local", "api01.test.local"));
        assert!(!mask_match("api??.test.local", "api1.test.local"));
        assert!(mask_match("[ab]*.lab", "alpha.lab"));
        assert!(!mask_match("[!ab]*.lab", "alpha.lab"));
        assert!(mask_match("*.playstation.com.*", "x.playstation.com.y"));
    }
}
