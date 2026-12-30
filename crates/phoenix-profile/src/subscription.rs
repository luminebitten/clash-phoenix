//! Decodes subscription responses, links and pasted nodes.

mod deep_link;
mod error;
mod masking;
pub mod share_links;

pub use deep_link::{SubscriptionLink, decode_subscription_link};
pub use error::SubscriptionError;
pub use masking::{keep_url_origins, mask_err, mask_url};

use http::HeaderMap;
use percent_encoding::percent_decode_str;
use serde_yaml_ng::Mapping;
use share_links::ShareLinks;
use url::{Url, form_urlencoded};

pub enum SubscriptionBody<'a> {
    /// A Clash profile, as the provider wrote it.
    Clash(&'a str),
    /// The node list that providers send to v2rayN and similar clients.
    Links(ShareLinks),
}

pub struct SubscriptionDocument<'a> {
    pub body: SubscriptionBody<'a>,
    pub filename: Option<String>,
    pub usage: Option<SubscriptionUsage>,
    pub update_interval_minutes: Option<u64>,
    pub home: Option<String>,
}

pub struct SubscriptionUsage {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expire: u64,
}

/// Some providers append parameters to the path with `&` instead of `?`.
pub fn parse_subscription_url(input: &str) -> Result<Url, url::ParseError> {
    let mut url = Url::parse(input)?;
    if url.query().is_none()
        && let Some(index) = url.path().find('&')
    {
        let path = url.path().to_owned();
        url.set_path(&path[..index]);
        url.query_pairs_mut()
            .extend_pairs(form_urlencoded::parse(&path.as_bytes()[index + 1..]));
    }
    Ok(url)
}

/// The User-Agent for downloading subscriptions as the client named by `preset`. A missing or
/// unknown preset is Phoenix itself.
///
/// Providers pick the format and the nodes to send from it, so every preset must be a client that
/// gets a format `decode_subscription` reads.
pub fn subscription_user_agent(preset: Option<&str>, app_version: &str) -> String {
    match preset {
        Some("clash-verge") => "clash-verge/v2.4.0".into(),
        Some("clash-meta") => "clash.meta/v1.19.36".into(),
        Some("flclash") => "FlClash/v0.8.90 clash-verge".into(),
        Some("mihomo-party") => "mihomo.party/v1.8.0 (clash.meta)".into(),
        Some("v2rayn") => "v2rayN/7.0".into(),
        // Without the core's name some providers assume the original Clash and leave out every
        // node it does not support.
        _ => format!("clash-phoenix/v{app_version} (clash.meta)"),
    }
}

pub fn decode_subscription<'a>(
    url: &Url,
    headers: &HeaderMap,
    body: &'a str,
) -> Result<SubscriptionDocument<'a>, SubscriptionError> {
    let body = decode_body(body.trim_start_matches('\u{feff}'))?;

    let usage = headers.iter().find_map(|(name, value)| {
        let prefix = name.as_str().strip_suffix("subscription-userinfo")?;
        if !prefix.is_empty() && !prefix.ends_with('-') {
            return None;
        }

        let value = value.to_str().unwrap_or("");
        Some(SubscriptionUsage {
            upload: find_field(value, "upload", parse_usage_value).unwrap_or(0),
            download: find_field(value, "download", parse_usage_value).unwrap_or(0),
            total: find_field(value, "total", |field| field.parse().ok()).unwrap_or(0),
            expire: find_field(value, "expire", |field| field.parse().ok()).unwrap_or(0),
        })
    });
    let update_interval_minutes = headers.get("profile-update-interval").and_then(|value| {
        let hours = value.to_str().ok()?.parse::<u64>().ok()?;
        hours.checked_mul(60)
    });
    let home = headers
        .get("profile-web-page-url")
        .and_then(|value| value.to_str().ok())
        .and_then(normalize_profile_home_url);

    Ok(SubscriptionDocument {
        body,
        filename: subscription_filename(url, headers),
        usage,
        update_interval_minutes,
        home,
    })
}

fn decode_body(body: &str) -> Result<SubscriptionBody<'_>, SubscriptionError> {
    let error = match serde_yaml_ng::from_str::<Mapping>(body) {
        Ok(yaml) if yaml.contains_key("proxies") || yaml.contains_key("proxy-providers") => {
            return Ok(SubscriptionBody::Clash(body));
        }
        Ok(_) => SubscriptionError::MissingProviders,
        Err(error) => SubscriptionError::InvalidYaml(error),
    };
    // An error page can show an example link.
    if body.trim_start().starts_with('<') {
        return Err(error);
    }
    share_links::parse(body)
        // A web address in an error message also reads as an HTTP proxy.
        .filter(|links| links.proxies.iter().any(|node| node["type"] != "http"))
        .map(SubscriptionBody::Links)
        .ok_or(error)
}

fn subscription_filename(url: &Url, headers: &HeaderMap) -> Option<String> {
    if let Some(filename) = headers.get("content-disposition").and_then(disposition_filename) {
        return Some(filename);
    }
    let filename = url.path().rsplit('/').next()?;
    let filename = percent_decode_str(filename).decode_utf8_lossy();
    if filename.trim().is_empty() {
        return None;
    }
    Some(filename.into_owned())
}

fn disposition_filename(header: &http::HeaderValue) -> Option<String> {
    let mut quoted = false;
    let mut escaped = false;
    let fields = header.as_bytes().split(|&byte| {
        if escaped {
            escaped = false;
        } else if quoted && byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            quoted = !quoted;
        } else if !quoted && byte == b';' {
            return true;
        }
        false
    });

    let mut plain = None;
    for field in fields {
        let Some((key, value)) = std::str::from_utf8(field).ok().and_then(|s| s.split_once('=')) else {
            continue;
        };
        let value = value.trim();
        if key.trim().eq_ignore_ascii_case("filename*") {
            let encoded = value.splitn(3, '\'').nth(2).unwrap_or(value);
            if let Ok(name) = percent_decode_str(encoded).decode_utf8()
                && !name.trim().is_empty()
            {
                return Some(name.into_owned());
            }
        } else if plain.is_none() && key.trim().eq_ignore_ascii_case("filename") {
            let name = unquote_filename(value);
            if !name.trim().is_empty() {
                plain = Some(name);
            }
        }
    }
    plain
}

fn unquote_filename(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return value.to_owned();
    };
    let mut chars = inner.chars();
    let mut name = String::with_capacity(inner.len());
    while let Some(ch) = chars.next() {
        name.push(if ch == '\\' { chars.next().unwrap_or(ch) } else { ch });
    }
    name
}

pub fn normalize_profile_home_url(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;

    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }

    url.host_str()?;
    Some(url.as_str().into())
}

fn find_field<'a, T>(target: &'a str, key: &str, mut parse: impl FnMut(&'a str) -> Option<T>) -> Option<T> {
    target.split(';').map(str::trim).find_map(|s| {
        let (name, value) = s.split_once('=')?;
        if name != key {
            return None;
        }

        parse(value)
    })
}

fn parse_usage_value(field: &str) -> Option<u64> {
    field.parse::<u64>().ok().or_else(|| {
        field
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0 && *value < u64::MAX as f64)
            .map(|value| value as u64)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn repairs_path_parameters_only_without_a_query() -> Result<(), url::ParseError> {
        let url = parse_subscription_url("https://example.com/a%26b&x=%2B+y&x=a%20b#part")?;
        assert_eq!(url.as_str(), "https://example.com/a%26b?x=%2B+y&x=a+b#part");

        for input in ["https://example.com/a&b?", "https://example.com/a&b?x=1#part"] {
            assert_eq!(parse_subscription_url(input)?.as_str(), input);
        }
        Ok(())
    }

    #[test]
    fn decodes_metadata_and_preserves_provider_only_yaml() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("https://example.com/fallback.yaml")?;
        let mut headers = HeaderMap::new();
        headers.insert(
            "content-disposition",
            HeaderValue::from_static("attachment; filename*=UTF-8''My%20Profile.yaml; filename=fallback.yaml"),
        );
        headers.insert(
            "x-amz-meta-subscription-userinfo",
            HeaderValue::from_static("upload=1; download=2; total=3; expire=4"),
        );
        headers.insert("profile-update-interval", HeaderValue::from_static("2"));
        headers.insert(
            "profile-web-page-url",
            HeaderValue::from_static(" https://example.com "),
        );
        let yaml = "# keep this comment\nproxy-providers: {}\n";
        let body = format!("\u{feff}{yaml}");

        let document = decode_subscription(&url, &headers, &body)?;
        assert!(matches!(document.body, SubscriptionBody::Clash(body) if body == yaml));
        assert_eq!(document.filename.as_deref(), Some("My Profile.yaml"));
        assert_eq!(document.update_interval_minutes, Some(120));
        assert_eq!(document.home.as_deref(), Some("https://example.com/"));
        let usage = document.usage.ok_or("missing subscription usage")?;
        assert_eq!((usage.upload, usage.download, usage.total, usage.expire), (1, 2, 3, 4));
        Ok(())
    }

    #[test]
    fn reads_node_lists_but_not_error_pages() -> Result<(), Box<dyn std::error::Error>> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let links = "trojan://example@127.0.0.1:443#One\r\nunknown://node\r\nsocks5://127.0.0.1:1080#Two\r\n";
        for body in [links.to_owned(), STANDARD.encode(links)] {
            let SubscriptionBody::Links(links) = decode_body(&body)? else {
                return Err("expected a node list".into());
            };
            let names: Vec<_> = links.proxies.iter().map(|node| &node["name"]).collect();
            assert_eq!(names, ["One", "Two"]);
            assert_eq!(links.failed, 1);
        }
        for body in [
            "<html>\ntrojan://example@127.0.0.1:443#Example\n</html>",
            "Expired. Renew at\nhttps://example.com/renew",
            "https://example.com/renew",
            "expired",
            "",
        ] {
            assert!(decode_body(body).is_err(), "{body}");
        }
        assert!(matches!(
            decode_body("message: trojan"),
            Err(SubscriptionError::MissingProviders)
        ));
        Ok(())
    }

    // Fractional upload/download values used to parse as 0 (#8850).
    #[test]
    fn parses_fractional_usage_values() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("https://example.com/sub.yaml")?;
        let mut headers = HeaderMap::new();
        headers.insert(
            "subscription-userinfo",
            HeaderValue::from_static(
                "upload=21679083060.1; download=5684389285.4; total=85899345920; expire=1800801383",
            ),
        );

        let document = decode_subscription(&url, &headers, "proxies: []")?;
        let usage = document.usage.ok_or("missing subscription usage")?;
        assert_eq!(
            (usage.upload, usage.download, usage.total, usage.expire),
            (21679083060, 5684389285, 85899345920, 1800801383)
        );
        Ok(())
    }

    #[test]
    fn falls_back_when_suggested_filename_is_invalid_or_empty() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("https://example.com/url.yaml?token=value")?;
        let root_url = Url::parse("https://example.com/")?;
        for (disposition, url, expected) in [
            (
                "attachment; filename*=UTF-8''%FF; filename=valid.yaml",
                &url,
                Some("valid.yaml"),
            ),
            (
                "attachment; filename*=UTF-8''; filename=valid.yaml",
                &url,
                Some("valid.yaml"),
            ),
            ("attachment; filename*=UTF-8''%FF", &url, Some("url.yaml")),
            ("attachment; filename=", &root_url, None),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert("content-disposition", HeaderValue::from_static(disposition));
            let document = decode_subscription(url, &headers, "proxies: []")?;
            assert_eq!(document.filename.as_deref(), expected);
        }
        Ok(())
    }

    #[test]
    fn reads_filename_parameters_before_falling_back_to_the_url_path() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("https://example.invalid/sub.yaml#my/notes")?;
        for (disposition, expected) in [
            (r#"attachment; FileName="My; \"Work\".yaml""#, r#"My; "Work".yaml"#),
            ("attachment; filename*=UTF-8'en'Work%27%27s.yaml", "Work''s.yaml"),
            ("attachment", "sub.yaml"),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert("content-disposition", HeaderValue::from_static(disposition));
            let document = decode_subscription(&url, &headers, "proxies: []")?;
            assert_eq!(document.filename.as_deref(), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn ignores_overflowing_server_interval() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("https://example.com/My%20Profile.yaml?token=value")?;
        let mut headers = HeaderMap::new();
        headers.insert("profile-update-interval", HeaderValue::from_str(&u64::MAX.to_string())?);

        let document = decode_subscription(&url, &headers, "proxies: []")?;
        assert_eq!(document.update_interval_minutes, None);
        assert_eq!(document.filename.as_deref(), Some("My Profile.yaml"));
        Ok(())
    }
}
